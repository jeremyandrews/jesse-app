//! The cloud's author (DJ45): a cloud run chooses its author and overflows as a Studio run
//! does. `claude`, `codex`, `kimi` or `any` (and the cloud's own `gemini`); while Claude is held
//! in the cloud a never started `any` run starts on the first available cloud overflow agent;
//! an agent whose cloud credential failed is passed over for a while; the author never reviews
//! its own run. The agents and the registry are fakes, the Job side is what the cloud's watcher
//! hands the record, called directly: nothing here calls Codex, Claude, Fireworks or a cluster.
//! Every time is an explicit instant, on tokio's paused clock: nothing sleeps.

use super::*;
use crate::devjob::cloud as dc;
use crate::hostrun::author::*;
use std::collections::BTreeMap;

/// A fixed "now": 2026-11-30 12:00 UTC.
const NOW: u64 = 1_796_040_000_000;
const MINUTE: u64 = 60 * 1000;
const HOUR: u64 = 60 * MINUTE;

/// The registry as the reviewers see it: Codex on the Codex harness, Kimi and Claude on Claude
/// Code.
#[derive(Default)]
struct Registry;

impl Reviewer for Registry {
    fn check(&self, id: &str) -> Result<ReviewerInfo, String> {
        let (label, harness) = match id {
            "codex-write" => ("Codex", "codex"),
            "kimi" => ("Kimi K3.1 Pro", "claude-code"),
            "opus" => ("Claude Opus", "claude-code"),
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
        _call: ReviewCall,
    ) -> Pin<Box<dyn Future<Output = Result<String, String>> + Send>> {
        Box::pin(async { Err("no review in these tests".to_string()) })
    }
}

/// The Studio's author resolution, faked: Codex's model `gpt-test`, Kimi's `kimi-test`.
struct Models;

impl Authors for Models {
    fn kit(&self, a: Author) -> Result<AuthorKit, String> {
        match a {
            Author::Codex => Ok(AuthorKit {
                launch: AuthorLaunch {
                    program: "/bin/echo".into(),
                    model: Some("gpt-test".into()),
                    ..AuthorLaunch::default()
                },
                token: None,
            }),
            Author::Kimi => Ok(AuthorKit {
                launch: AuthorLaunch {
                    program: "/bin/echo".into(),
                    model: Some("kimi-test".into()),
                    ..AuthorLaunch::default()
                },
                token: Some("fw-never-in-the-cloud".into()),
            }),
            Author::Claude | Author::Antigravity => Err("not a cloud author".into()),
        }
    }
}

fn cloud_rig_with(s: &Scratch, defaults: &[&str]) -> Rig {
    vault_fixture(s);
    remote_fixture(s);
    let mut st = settings(s);
    st.max_concurrent = 10;
    st.max_per_repo = 10;
    st.default_reviewers = defaults.iter().map(|d| d.to_string()).collect();
    let r = rig_with(s, st);
    r.svc.attach_reviewer(Arc::new(Registry));
    r.svc.attach_authors(Arc::new(Models));
    r
}

pub(super) fn cloud_rig(s: &Scratch) -> Rig {
    cloud_rig_with(s, &[])
}

fn part(agent: Option<&str>) -> Option<CloudPart> {
    Some(CloudPart {
        agent: agent.map(str::to_string),
        ..CloudPart::default()
    })
}

/// A queued cloud run asking for `agent`, its wait pinned to `at` seconds past a fixed instant.
pub(super) fn queued(r: &Rig, slug: &str, agent: Option<&str>, at: u64) -> String {
    let id = r
        .svc
        .create_on(&free_in("o/n", slug), part(agent))
        .unwrap()
        .run_id;
    update_run(&r.svc.settings.run_dir(&id), |x| {
        x.queued_at = Some(rfc(1_794_000_000_000 + at * 1000));
    })
    .unwrap();
    id
}

/// Take the next run for a cloud slot at `now` and name its Job `job`: the drain's own order.
async fn take(r: &Rig, s: &Scratch, now: u64, job: &str) -> Option<RunRecord> {
    let rec = r.svc.take_for_cloud_at(&s.notes(), now)?;
    r.svc
        .note_job(&rec.run_id, job, &format!("jesse/{}", rec.run_id))
        .unwrap();
    r.svc.cloud_job_started(&rec.run_id).await;
    r.svc.get(&rec.run_id)
}

/// Claude held in the cloud: a Claude run taken and refused by the usage limit, held until
/// three hours past [`NOW`].
async fn hold_claude(r: &Rig, s: &Scratch) -> String {
    let id = queued(r, "held", Some("claude"), 0);
    let took = take(r, s, NOW, "job-held").await.unwrap();
    assert_eq!(took.run_id, id);
    r.svc
        .cloud_held("job-held", Some(NOW + 3 * HOUR), NOW)
        .unwrap()
        .expect("held");
    assert!(r.svc.cloud_hold_pass());
    id
}

fn pushes(r: &Rig) -> Vec<(String, String, String)> {
    lock(&r.rec.pushes).clone()
}

fn titled(r: &Rig, prefix: &str) -> Vec<(String, String, String)> {
    pushes(r)
        .into_iter()
        .filter(|p| p.0.starts_with(prefix))
        .collect()
}

/// The Job a record executes as now, by the cloud's own builder: its spec and its env.
fn job_env(r: &Rig, rec: &RunRecord) -> (DevJobSpec, BTreeMap<String, String>, Value) {
    let section = r.svc.section_of(&rec.run_id).unwrap();
    let run = dc::record_job(
        rec,
        &section,
        dc::MergeDecision::No,
        crate::devjob::Agent::Claude,
        120,
        None,
        &[],
    )
    .unwrap();
    let extras = crate::devjob::CloudJobExtras {
        run_id: run.run_id.clone(),
        merge: run.merge.clone(),
        merge_deny: String::new(),
        resources: dc::CloudSettings::default().job_resources(),
        services: false,
        agent_idle_minutes: dc::DEFAULT_AGENT_IDLE_MINUTES,
        chain: run.chain.clone(),
        review: run.review,
        secret: crate::devjob::cloud::DEFAULT_SECRET.into(),
        claude_model: dc::CloudSettings::default().model,
    };
    let job =
        crate::devjob::build_cloud_job("jesse-dev", "job", "cm", "img", &run.spec, &extras, "turn");
    let job = serde_json::to_value(job).unwrap();
    let env = job["spec"]["template"]["spec"]["containers"][0]["env"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            (
                e["name"].as_str().unwrap().to_string(),
                e["value"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect();
    let ann = job["metadata"]["annotations"][crate::devjob::ANN_SPEC].clone();
    (run.spec, env, ann)
}

fn report(agent: &str, kind: Option<&str>, message: &str) -> crate::devjob::DevJobReport {
    let mut r = crate::devjob::DevJobReport {
        status: "failed".into(),
        failure: Some("agent exited 1".into()),
        agent: Some(agent.into()),
        agent_exit: Some("1".into()),
        agent_final_message: Some(message.into()),
        ..Default::default()
    };
    if let Some(k) = kind {
        r.extra.insert(dc::FAILURE_KIND_KEY.into(), k.into());
    }
    r
}

#[tokio::test(start_paused = true)]
async fn a_held_cloud_any_run_starts_on_codex_and_reads_as_a_studio_run_does() {
    let s = Scratch::new();
    let r = cloud_rig(&s);
    let held = hold_claude(&r, &s).await;
    let b = queued(&r, "b", None, 1);
    assert_eq!(
        r.svc.get(&b).unwrap().agent_choice(),
        None,
        "any, the default"
    );

    let rec = take(&r, &s, NOW + MINUTE, "job-b")
        .await
        .expect("b overflows");
    assert_eq!(rec.run_id, b);
    assert_eq!(rec.status, RunStatus::Running);
    assert_eq!(rec.author, Some(Author::Codex));
    assert_eq!(rec.fixed_author(), Some(Author::Codex));
    assert_eq!(rec.author_model().as_deref(), Some("gpt-test"));
    let launch = rec.author_launch.clone().unwrap();
    assert_eq!(launch.program, "codex", "the image's own, not the Studio's");
    assert_eq!(launch.codex_login_home, None, "never the Studio's login");
    assert_eq!(
        rec.overflow.as_deref(),
        Some("Claude is held in the cloud for the usage limit")
    );
    assert_eq!(rec.cloud_limit(), None, "an overflow is never held");
    // The held Claude run still waits for its reset.
    assert_eq!(r.svc.get(&held).unwrap().status, RunStatus::Queued);

    // The push, the Runs JSON, devjob_status and the start's answer read as a Studio run's.
    assert_eq!(
        titled(&r, "Run started on"),
        vec![(
            "Run started on Codex".to_string(),
            format!(
                "{b} started on Codex (gpt-test): Claude is held in the cloud for the usage limit"
            ),
            b.clone()
        )]
    );
    let row = run_json(&rec);
    assert_eq!(row["host"], "cloud");
    assert_eq!(row["agent"], "any");
    assert_eq!(row["author"], "codex");
    assert_eq!(row["author_model"], "gpt-test");
    assert_eq!(
        rec.served_author(),
        (json!("any"), json!("codex"), json!("gpt-test"))
    );
    let served = served_agent(&rec);
    assert_eq!(served["author"], "codex");
    assert_eq!(
        served["overflow"],
        "Claude is held in the cloud for the usage limit"
    );

    // The Job runs Codex on the model the Studio's resolution names; MODEL is Claude's only.
    let (spec, env, ann) = job_env(&r, &rec);
    assert_eq!(spec.agent, crate::devjob::Agent::Codex);
    assert_eq!(env["AGENT"], "codex");
    assert_eq!(env["CODEX_MODEL"], "gpt-test");
    assert_eq!(env["MODEL"], "");
    assert!(!env.contains_key("KIMI_MODEL"));
    let ann: crate::devjob::SpecAnnotation = serde_json::from_str(ann.as_str().unwrap()).unwrap();
    assert_eq!(ann.agent, "codex");
    assert_eq!(ann.author_model.as_deref(), Some("gpt-test"));

    // The report's front matter names the author as a Studio report does.
    let text = format!("---\ndevjob: job-b\nrepo: o/n\noutcome: failed\nhost: cloud\nrun: {b}\n---\n\n# Cloud run\n");
    let with = with_author_front_matter(text.clone(), &rec);
    assert!(
        with.contains(&format!(
            "run: {b}\nauthor: codex\nauthor-model: gpt-test\noverflow: Claude is held in the cloud for the usage limit\n---\n"
        )),
        "{with}"
    );
    assert_eq!(author_front_matter(&rec), "author: codex\nauthor-model: gpt-test\noverflow: Claude is held in the cloud for the usage limit\n");
}

#[tokio::test(start_paused = true)]
async fn a_codex_credential_failure_falls_to_kimi_with_one_push_and_codex_returns_after_the_window()
{
    let s = Scratch::new();
    let r = cloud_rig(&s);
    hold_claude(&r, &s).await;
    let b = queued(&r, "b", None, 1);
    let rec = take(&r, &s, NOW, "job-b").await.unwrap();
    assert_eq!(rec.author, Some(Author::Codex));

    // The report names the credential by its fields alone.
    let failed = report("codex", Some("credential"), "401 Unauthorized");
    assert_eq!(dc::credential_refusal(&failed), Some(Author::Codex));
    assert_eq!(
        dc::credential_refusal(&report("kimi", Some("credential"), "")),
        Some(Author::Kimi)
    );
    assert_eq!(
        dc::credential_refusal(&report("codex", None, "401 Unauthorized")),
        None
    );
    assert_eq!(
        dc::credential_refusal(&report("claude", Some("credential"), "")),
        None
    );
    let mut ok = failed.clone();
    ok.status = "ok".into();
    assert_eq!(dc::credential_refusal(&ok), None);

    let out = r
        .svc
        .cloud_credential_failed_and_push("job-b", Author::Codex, NOW)
        .await
        .unwrap()
        .expect("owned");
    assert!(out.requeued && out.first);
    let rec = r.svc.get(&b).unwrap();
    assert_eq!(rec.status, RunStatus::Queued);
    assert_eq!(
        rec.author, None,
        "it never started: its author is open again"
    );
    assert_eq!(rec.author_launch, None);
    assert_eq!(rec.overflow, None);
    assert_eq!(rec.fixed_author(), None);
    let c = rec.cloud.clone().unwrap();
    assert_eq!(c.credential_refused, vec!["job-b".to_string()]);
    assert!(c.jobs.is_empty() && c.job_name.is_none());
    assert!(rec.owns_job("job-b"));
    assert!(!r
        .svc
        .cloud_agent_available(Author::Codex, NOW + 59 * MINUTE));
    assert!(r.svc.cloud_agent_available(Author::Codex, NOW + HOUR));
    let failed_pushes = titled(&r, "Cloud Codex credential failed");
    assert_eq!(failed_pushes.len(), 1);
    assert!(failed_pushes[0]
        .1
        .contains("CODEX_AUTH_JSON or OPENAI_API_KEY"));
    assert!(failed_pushes[0].1.contains("job-b"));

    // The next take starts it on Kimi.
    let rec = take(&r, &s, NOW + MINUTE, "job-b2").await.unwrap();
    assert_eq!(rec.run_id, b);
    assert_eq!(rec.author, Some(Author::Kimi));
    assert_eq!(rec.author_model().as_deref(), Some("kimi-test"));
    let (_, env, _) = job_env(&r, &rec);
    assert_eq!(env["AGENT"], "kimi");
    assert_eq!(env["KIMI_MODEL"], "kimi-test");
    assert!(!env.contains_key("CODEX_MODEL"));
    assert!(
        env.values().all(|v| !v.contains("fw-never-in-the-cloud")),
        "the Studio's Kimi key never reaches a cloud Job"
    );
    assert_eq!(
        titled(&r, "Run started on")
            .into_iter()
            .map(|p| p.0)
            .collect::<Vec<_>>(),
        vec!["Run started on Codex", "Run started on Kimi"]
    );

    // A run asked for Codex by name fails on the same credential: no second push, and it is
    // not queued again (its report says what failed).
    let d = queued(&r, "d", Some("codex"), 2);
    let rec = take(&r, &s, NOW + 2 * MINUTE, "job-d").await.unwrap();
    assert_eq!(rec.run_id, d, "a Codex run never waits on Claude");
    let out = r
        .svc
        .cloud_credential_failed_and_push("job-d", Author::Codex, NOW + 2 * MINUTE)
        .await
        .unwrap()
        .unwrap();
    assert!(!out.requeued && !out.first);
    assert_eq!(r.svc.get(&d).unwrap().status, RunStatus::Running);
    assert_eq!(titled(&r, "Cloud Codex credential failed").len(), 1);

    // After the window Codex takes the next overflow again.
    let e = queued(&r, "e", None, 3);
    let rec = take(&r, &s, NOW + 2 * MINUTE + HOUR, "job-e")
        .await
        .unwrap();
    assert_eq!(rec.run_id, e);
    assert_eq!(rec.author, Some(Author::Codex));
}

#[tokio::test(start_paused = true)]
async fn with_every_overflow_agent_out_an_any_run_waits_as_today() {
    let s = Scratch::new();
    let r = cloud_rig(&s);
    hold_claude(&r, &s).await;
    for (slug, agent, job, a) in [
        ("c", "codex", "job-c", Author::Codex),
        ("k", "kimi", "job-k", Author::Kimi),
    ] {
        queued(&r, slug, Some(agent), 1);
        take(&r, &s, NOW, job).await.unwrap();
        r.svc.cloud_credential_failed(job, a, NOW).unwrap().unwrap();
    }
    let b = queued(&r, "b", None, 2);
    assert!(r.svc.take_for_cloud_at(&s.notes(), NOW + MINUTE).is_none());
    let rec = r.svc.get(&b).unwrap();
    assert_eq!(rec.status, RunStatus::Queued);
    assert_eq!(rec.waiting_for.as_deref(), Some(WAITING_CLOUD_LIMIT));
    assert_eq!(rec.author, None);
    // Overflow off by config waits the same way.
    r.svc.set_cloud_overflow(Vec::new(), 60);
    assert!(r
        .svc
        .take_for_cloud_at(&s.notes(), NOW + 2 * HOUR)
        .is_none());
}

#[tokio::test(start_paused = true)]
async fn a_claude_cloud_run_never_overflows_and_a_held_any_run_stays_on_claude() {
    let s = Scratch::new();
    let r = cloud_rig(&s);
    // An `any` run that started on Claude and was refused is Claude's for life.
    let a = queued(&r, "a", None, 0);
    let rec = take(&r, &s, NOW, "job-a").await.unwrap();
    assert_eq!(rec.run_id, a);
    assert_eq!(rec.author, None);
    let (_, env, _) = job_env(&r, &rec);
    assert_eq!(env["AGENT"], "claude", "a Claude Job is what it was");
    assert_eq!(
        env["MODEL"], "opus",
        "the pool's model, never the account default"
    );
    assert!(!env.contains_key("CODEX_MODEL") && !env.contains_key("KIMI_MODEL"));
    r.svc
        .cloud_held("job-a", Some(NOW + 3 * HOUR), NOW)
        .unwrap()
        .unwrap();
    assert_eq!(r.svc.get(&a).unwrap().fixed_author(), Some(Author::Claude));
    let c = queued(&r, "c", Some("claude"), 1);
    assert!(r.svc.take_for_cloud_at(&s.notes(), NOW + MINUTE).is_none());
    for id in [&a, &c] {
        let rec = r.svc.get(id).unwrap();
        assert_eq!(rec.status, RunStatus::Queued, "{id}");
        assert_eq!(
            rec.waiting_for.as_deref(),
            Some(WAITING_CLOUD_LIMIT),
            "{id}"
        );
        assert_eq!(rec.author, None, "{id}");
    }
    assert!(titled(&r, "Run started on").is_empty());
    // At the reset the held run is the probe, on Claude, and the Claude run still waits.
    let rec = take(&r, &s, NOW + 3 * HOUR, "job-a2").await.unwrap();
    assert_eq!(rec.run_id, a);
    assert!(rec.cloud_limit().is_some_and(|l| l.probe));
    assert_eq!(rec.author, None);
}

#[tokio::test(start_paused = true)]
async fn an_overflow_job_is_never_the_probe_and_never_lifts_the_hold() {
    let s = Scratch::new();
    let r = cloud_rig(&s);
    let held = hold_claude(&r, &s).await;
    let b = queued(&r, "b", None, 1);
    let rec = take(&r, &s, NOW, "job-b").await.unwrap();
    assert_eq!(rec.run_id, b);
    // Its Job may be released while the hold is on; it is no probe.
    let probes = r.svc.cloud_hold_probes().expect("the hold is on");
    assert!(probes.contains("job-b"), "{probes:?}");
    assert!(!probes.contains("job-held"));
    assert!(!r.svc.cloud_probe_seen("job-b", true, NOW));
    assert!(!r.svc.cloud_probe_seen("job-b", true, NOW + 10 * MINUTE));
    assert!(r.svc.cloud_hold_pass(), "still held");
    // Claude's usage limit words in a Codex report are not Claude's limit.
    let words = report("codex", None, "You've hit your usage limit · resets 9am");
    assert_eq!(dc::limit_refusal(&words, None, NOW), None);
    // It reports, and the hold is still on.
    r.svc.cloud_ended(&CloudEnd {
        job: "job-b".into(),
        status: RunStatus::Reported,
        report_path: None,
        continued_as: None,
        error: None,
        leaks: Vec::new(),
        no_work: false,
        pull_request: None,
        wants_normal_round: None,
        handoff_checkpoint: None,
        blocked_main_red: None,
    });
    assert_eq!(r.svc.get(&b).unwrap().status, RunStatus::Reported);
    assert!(r.svc.cloud_hold_pass());
    assert!(r.svc.get(&held).unwrap().cloud_limit().is_some());
    assert!(titled(&r, "Runs resumed").is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_started_cloud_run_keeps_its_agent_across_continuations() {
    let s = Scratch::new();
    let r = cloud_rig(&s);
    hold_claude(&r, &s).await;
    let b = queued(&r, "b", None, 1);
    take(&r, &s, NOW, "job-b").await.unwrap();
    // Its Job hit its time limit and continues as a new one.
    r.svc.cloud_ended(&CloudEnd {
        job: "job-b".into(),
        status: RunStatus::Failed,
        report_path: Some("Inbox/x.md".into()),
        continued_as: Some("job-b-c2".into()),
        error: None,
        leaks: Vec::new(),
        no_work: false,
        pull_request: None,
        wants_normal_round: None,
        handoff_checkpoint: None,
        blocked_main_red: None,
    });
    let rec = r.svc.get(&b).unwrap();
    assert_eq!(rec.status, RunStatus::Running);
    assert_eq!(rec.author, Some(Author::Codex));
    assert_eq!(rec.fixed_author(), Some(Author::Codex));
    // The continuation Job is built from its Job's annotation by the continuation's own
    // builder: the agent and its model survive it, into the next Job's env.
    let (_, _, ann) = job_env(&r, &rec);
    let ann: crate::devjob::SpecAnnotation = serde_json::from_str(ann.as_str().unwrap()).unwrap();
    let next =
        crate::devjob::continuation_spec(&ann, "Go on.".into(), 30, crate::devjob::Agent::Claude)
            .unwrap();
    assert_eq!(next.agent, crate::devjob::Agent::Codex);
    assert_eq!(next.author_model.as_deref(), Some("gpt-test"));
    assert_eq!(next.model, None);
    let extras = crate::devjob::CloudJobExtras {
        run_id: b.clone(),
        merge: dc::MergeDecision::No,
        merge_deny: String::new(),
        resources: dc::CloudSettings::default().job_resources(),
        services: false,
        agent_idle_minutes: dc::DEFAULT_AGENT_IDLE_MINUTES,
        chain: None,
        review: None,
        secret: crate::devjob::cloud::DEFAULT_SECRET.into(),
        claude_model: dc::CloudSettings::default().model,
    };
    let job = serde_json::to_value(crate::devjob::build_cloud_job(
        "jesse-dev",
        "next",
        "cm",
        "img",
        &next,
        &extras,
        "turn",
    ))
    .unwrap();
    let env = job["spec"]["template"]["spec"]["containers"][0]["env"].to_string();
    assert!(env.contains(r#"{"name":"AGENT","value":"codex"}"#), "{env}");
    assert!(
        env.contains(r#"{"name":"CODEX_MODEL","value":"gpt-test"}"#),
        "{env}"
    );
    let mut kimi = ann.clone();
    kimi.agent = "kimi".into();
    kimi.author_model = Some("kimi-test".into());
    let next =
        crate::devjob::continuation_spec(&kimi, "Go on.".into(), 30, crate::devjob::Agent::Claude)
            .unwrap();
    assert_eq!(next.agent, crate::devjob::Agent::Kimi);
    assert_eq!(next.author_model.as_deref(), Some("kimi-test"));
    // A credential failure after it ran never puts it back in the queue.
    let out = r
        .svc
        .cloud_credential_failed("job-b-c2", Author::Codex, NOW + HOUR)
        .unwrap()
        .unwrap();
    assert!(!out.requeued);
    assert_eq!(r.svc.get(&b).unwrap().author, Some(Author::Codex));
    // Once Claude is free again, the run is still Codex's: its next Job says so.
    let rec = r.svc.get(&b).unwrap();
    let (_, env, _) = job_env(&r, &rec);
    assert_eq!(env["AGENT"], "codex");
    assert_eq!(env["CODEX_MODEL"], "gpt-test");
}

#[tokio::test(start_paused = true)]
async fn the_cloud_author_is_never_its_reviewer() {
    let s = Scratch::new();
    let r = cloud_rig_with(&s, &["codex-write"]);
    hold_claude(&r, &s).await;
    // A default reviewer that is the overflow's author is replaced: Claude, the Studio's,
    // reviews a Codex run while the Studio's Claude is not held.
    let b = queued(&r, "b", None, 1);
    assert_eq!(
        r.svc.get(&b).unwrap().reviewer_ids(),
        vec!["codex-write".to_string()]
    );
    let rec = take(&r, &s, NOW, "job-b").await.unwrap();
    assert_eq!(rec.author, Some(Author::Codex));
    assert_eq!(rec.reviewer_ids(), vec![CLAUDE_REVIEWER.to_string()]);
    // Naming the author as reviewer is refused at the start.
    let mut req = free_in("o/n", "c");
    req.reviewer = Some(crate::hostrun::review::ReviewerArg::One(
        "codex-write".into(),
    ));
    let e = r.svc.create_on(&req, part(Some("codex"))).unwrap_err();
    assert!(
        e.message().contains("the run's own author"),
        "{}",
        e.message()
    );
    // And in a later devjob_review.
    let mut req = free_in("o/n", "k");
    req.reviewer = Some(crate::hostrun::review::ReviewerArg::One("none".into()));
    let k = r.svc.create_on(&req, part(Some("kimi"))).unwrap().run_id;
    let rec = take(&r, &s, NOW, "job-k").await.unwrap();
    assert_eq!(rec.run_id, k, "a Kimi run never waits on Claude");
    assert_eq!(rec.author, Some(Author::Kimi));
    r.svc.cloud_ended(&CloudEnd {
        job: "job-k".into(),
        status: RunStatus::Reported,
        report_path: None,
        continued_as: None,
        error: None,
        leaks: Vec::new(),
        no_work: false,
        pull_request: None,
        wants_normal_round: None,
        handoff_checkpoint: None,
        blocked_main_red: None,
    });
    let e = r.svc.request_review(&k, "kimi", None, false).unwrap_err();
    assert!(
        e.message().contains("the run's own author"),
        "{}",
        e.message()
    );
}

/// A draft named `slug` for `host`, asking `agent` with `devjob-agent:`.
fn agent_draft(s: &Scratch, slug: &str, host: &str, agent: &str) -> String {
    let path = format!("Projects/drafts/{slug}.md");
    std::fs::write(
        s.notes().join(&path),
        format!(
            "---\ndevjob-repo: o/n\ndevjob-host: {host}\ndevjob-agent: {agent}\n---\n# x\n\n## PROMPT\nFix it.\n"
        ),
    )
    .unwrap();
    path
}

/// `devjob_start`'s arguments for `host`, asking `agent`.
fn start_args(host: &str, slug: &str, agent: &str) -> DevJobArgs {
    serde_json::from_value(json!({
        "host": host, "repo": "o/n", "prompt": "Fix it.", "branch_slug": slug, "agent": agent,
    }))
    .unwrap()
}

#[tokio::test(start_paused = true)]
async fn devjob_agent_and_devjob_start_give_the_same_author_on_both_hosts() {
    let s = Scratch::new();
    let r = cloud_rig(&s);
    let any = AgentChoice::Any;
    for (agent, want, fixed) in [
        ("claude", AgentChoice::Claude, Some(Author::Claude)),
        ("codex", AgentChoice::Codex, Some(Author::Codex)),
        ("kimi", AgentChoice::Kimi, Some(Author::Kimi)),
        ("any", any, None),
    ] {
        // devjob_start's `agent`, on the Studio and in the cloud.
        let studio_args = start_args("studio", &format!("st-{agent}"), agent);
        assert!(
            crate::devjob::plan_start(studio_args.clone(), crate::devjob::Agent::Claude).is_ok()
        );
        let choice = crate::devjob::studio_agent(&studio_args).unwrap();
        let studio = r
            .svc
            .create_as(&free_in("o/n", &format!("st-{agent}")), None, choice)
            .unwrap()
            .run_id;
        let cloud_args = start_args("cloud", &format!("cl-{agent}"), agent);
        let crate::devjob::StartPlan::Cloud(plan) =
            crate::devjob::plan_start(cloud_args, crate::devjob::Agent::Claude).unwrap()
        else {
            panic!("not a cloud start")
        };
        let cloud = r
            .svc
            .create_on(
                &free_in("o/n", &format!("cl-{agent}")),
                part(plan.agent.as_deref()),
            )
            .unwrap()
            .run_id;
        // A draft's `devjob-agent:`, on the Studio and in the cloud.
        let d_studio = r
            .svc
            .create_on(
                &by_draft(&agent_draft(&s, &format!("ds-{agent}"), "studio", agent)),
                None,
            )
            .unwrap()
            .run_id;
        let d_cloud = r
            .svc
            .create_on(
                &by_draft(&agent_draft(&s, &format!("dc-{agent}"), "cloud", agent)),
                part(None),
            )
            .unwrap()
            .run_id;
        for id in [&studio, &cloud, &d_studio, &d_cloud] {
            let rec = r.svc.get(id).unwrap();
            assert_eq!(rec.agent_choice().unwrap_or(any), want, "{agent} {id}");
            assert_eq!(rec.fixed_author(), fixed, "{agent} {id}");
            assert_eq!(rec.served_author().0, json!(want), "{agent} {id}");
        }
        assert!(r.svc.get(&cloud).unwrap().is_cloud());
        assert!(!r.svc.get(&studio).unwrap().is_cloud());
    }
    // No agent at all is `any` on both hosts.
    let a = r
        .svc
        .create_on(&free_in("o/n", "none-s"), None)
        .unwrap()
        .run_id;
    let b = r
        .svc
        .create_on(&free_in("o/n", "none-c"), part(None))
        .unwrap()
        .run_id;
    for id in [&a, &b] {
        assert_eq!(r.svc.get(id).unwrap().served_author().0, json!("any"));
    }
    // Gemini is the cloud's own: refused on the Studio, kept in the cloud.
    assert!(crate::devjob::plan_start(
        start_args("studio", "g", "gemini"),
        crate::devjob::Agent::Claude
    )
    .is_err());
    assert!(r
        .svc
        .create_on(&by_draft(&agent_draft(&s, "gs", "studio", "gemini")), None)
        .is_err());
    let g = r
        .svc
        .create_on(
            &by_draft(&agent_draft(&s, "gc", "cloud", "gemini")),
            part(None),
        )
        .unwrap()
        .run_id;
    let rec = r.svc.get(&g).unwrap();
    assert!(rec.cloud_gemini() && rec.claude_free());
    assert_eq!(rec.served_author().1, json!("gemini"));
    // The cluster runs neither kimi nor any.
    for agent in ["kimi", "any"] {
        let e = crate::devjob::plan_start(
            start_args("cluster", "x", agent),
            crate::devjob::Agent::Claude,
        )
        .unwrap_err();
        assert!(e.contains("host \"studio\" or \"cloud\""), "{e}");
    }
    assert!(crate::devjob::plan_start(
        start_args("cloud", "x", "nope"),
        crate::devjob::Agent::Claude
    )
    .is_err());
}

#[test]
fn cloud_overflow_settings_default_to_the_studios_and_are_checked() {
    let studio = vec!["kimi".to_string()];
    let c = dc::CloudSettings::default();
    assert_eq!(c.credential_retry_minutes, 60);
    assert_eq!(c.overflow(&studio), vec![Author::Kimi]);
    let t: dc::CloudToml =
        toml::from_str("overflow_agents = [\"codex\"]\ncredential_retry_minutes = 15\n").unwrap();
    let c = dc::CloudSettings::from_toml(Some(t), "/home/x");
    assert_eq!(c.overflow(&studio), vec![Author::Codex]);
    assert_eq!(c.credential_retry_minutes, 15);
    let t: dc::CloudToml = toml::from_str(
        "enabled = true\noverflow_agents = [\"claude\"]\ncredential_retry_minutes = 0\n",
    )
    .unwrap();
    let problems = dc::CloudSettings::from_toml(Some(t), "/home/x").problems(true);
    assert!(
        problems
            .iter()
            .any(|p| p.starts_with("[devjob.cloud] overflow_agents: claude")),
        "{problems:?}"
    );
    assert!(
        problems
            .iter()
            .any(|p| p.contains("credential_retry_minutes must be at least 1")),
        "{problems:?}"
    );
}

/// The cloud's Jobs, faked for the default agent alone.
struct DefaultCloud(crate::devjob::Agent);

impl CloudJobs for DefaultCloud {
    fn cancel<'a>(
        &'a self,
        _job: &'a str,
    ) -> Pin<Box<dyn Future<Output = Result<CloudCancel, String>> + Send + 'a>> {
        Box::pin(async { Ok(CloudCancel::Stopping) })
    }

    fn default_agent(&self) -> crate::devjob::Agent {
        self.0
    }
}

#[tokio::test(start_paused = true)]
async fn a_credential_retry_puts_back_the_reviewers_the_run_asked_for() {
    let s = Scratch::new();
    let r = cloud_rig_with(&s, &["codex-write"]);
    hold_claude(&r, &s).await;
    let b = queued(&r, "b", None, 1);
    let asked = r.svc.get(&b).unwrap();
    let rec = take(&r, &s, NOW, "job-b").await.unwrap();
    assert_eq!(rec.reviewer_ids(), vec![CLAUDE_REVIEWER.to_string()]);
    r.svc
        .cloud_credential_failed("job-b", Author::Codex, NOW)
        .unwrap()
        .unwrap();
    let back = r.svc.get(&b).unwrap();
    assert_eq!(back.reviewer_ids(), vec!["codex-write".to_string()]);
    assert_eq!(back.substituted, asked.substituted);
    assert_eq!(back.reviewers_source, asked.reviewers_source);
    assert_eq!(back.cloud.unwrap().reviewers_before_author, None);
    // On Kimi, the run is reviewed by the Codex it asked for.
    let rec = take(&r, &s, NOW + MINUTE, "job-b2").await.unwrap();
    assert_eq!(rec.author, Some(Author::Kimi));
    assert_eq!(rec.reviewer_ids(), vec!["codex-write".to_string()]);
}

#[tokio::test(start_paused = true)]
async fn a_credential_failure_seen_twice_is_set_aside_once_and_survives_a_restart() {
    let s = Scratch::new();
    let r = cloud_rig(&s);
    hold_claude(&r, &s).await;
    let b = queued(&r, "b", None, 1);
    take(&r, &s, NOW, "job-b").await.unwrap();
    let first = r
        .svc
        .cloud_credential_failed_and_push("job-b", Author::Codex, NOW)
        .await
        .unwrap()
        .unwrap();
    assert!(first.requeued && first.first);
    // The pass stopped before the Job was marked reported: the next pass sets it aside again,
    // and nothing is recorded or pushed twice.
    let again = r
        .svc
        .cloud_credential_failed_and_push("job-b", Author::Codex, NOW + MINUTE)
        .await
        .unwrap()
        .expect("still the run's");
    assert!(again.requeued && !again.first);
    assert_eq!(titled(&r, "Cloud Codex credential failed").len(), 1);
    let failures = r.svc.get(&b).unwrap().cloud.unwrap().credential_failures;
    assert_eq!(failures.len(), 1, "{failures:?}");
    // A bridge restarted on the same runs keeps Codex out until the window ends.
    let restarted = rig_with(&s, r.svc.settings.clone());
    restarted.svc.attach_authors(Arc::new(Models));
    restarted.svc.attach_reviewer(Arc::new(Registry));
    assert!(!restarted
        .svc
        .cloud_agent_available(Author::Codex, NOW + 59 * MINUTE));
    assert!(restarted
        .svc
        .cloud_agent_available(Author::Codex, NOW + HOUR));
    let rec = restarted
        .svc
        .take_for_cloud_at(&s.notes(), NOW + 2 * MINUTE)
        .unwrap();
    assert_eq!(rec.run_id, b);
    assert_eq!(rec.author, Some(Author::Kimi));
}

#[tokio::test(start_paused = true)]
async fn a_report_naming_another_agent_puts_no_agent_out() {
    let s = Scratch::new();
    let r = cloud_rig(&s);
    let k = queued(&r, "k", Some("kimi"), 1);
    take(&r, &s, NOW, "job-k").await.unwrap();
    let out = r
        .svc
        .cloud_credential_failed_and_push("job-k", Author::Codex, NOW)
        .await
        .unwrap();
    assert!(out.is_none());
    assert!(r.svc.cloud_agent_available(Author::Codex, NOW));
    assert!(titled(&r, "Cloud").is_empty());
    let rec = r.svc.get(&k).unwrap();
    assert_eq!(rec.status, RunStatus::Running);
    assert!(rec.cloud.unwrap().credential_failures.is_empty());
}

#[tokio::test(start_paused = true)]
async fn a_cloud_kimi_run_takes_messages_whatever_the_clouds_default() {
    let s = Scratch::new();
    let r = cloud_rig(&s);
    r.svc
        .attach_cloud(Arc::new(DefaultCloud(crate::devjob::Agent::Gemini)));
    let k = queued(&r, "k", Some("kimi"), 1);
    let x = queued(&r, "x", Some("codex"), 2);
    let g = queued(&r, "g", None, 3);
    for (id, job) in [(&k, "job-k"), (&x, "job-x"), (&g, "job-g")] {
        let rec = take(&r, &s, NOW, job).await.unwrap();
        assert_eq!(&rec.run_id, id);
    }
    assert!(r.svc.takes_messages(&r.svc.get(&k).unwrap()));
    assert!(r.svc.takes_messages(&r.svc.get(&x).unwrap()));
    // The cloud's Gemini default still runs Gemini, which takes none.
    let g = r.svc.get(&g).unwrap();
    assert!(g.cloud_gemini());
    assert!(!r.svc.takes_messages(&g));
}

#[tokio::test(start_paused = true)]
async fn a_run_the_cloud_refuses_after_its_author_is_fixed_leaves_no_pending_push() {
    let s = Scratch::new();
    let r = cloud_rig(&s);
    hold_claude(&r, &s).await;
    let b = queued(&r, "b", None, 1);
    let rec = r.svc.take_for_cloud_at(&s.notes(), NOW).unwrap();
    assert_eq!(rec.author, Some(Author::Codex));
    assert!(lock(&r.svc.cloud_overflow).started.contains_key(&b));
    r.svc.refused_by_cloud(&b, "its prompt is gone");
    assert!(lock(&r.svc.cloud_overflow).started.is_empty());
    let c = queued(&r, "c", None, 2);
    r.svc.take_for_cloud_at(&s.notes(), NOW).unwrap();
    r.svc.return_from_cloud(&c, "no worker");
    assert!(lock(&r.svc.cloud_overflow).started.is_empty());
}

#[test]
fn a_cloud_kimi_job_names_the_kimi_model_without_the_studios_key() {
    let none = |_: &str| None;
    assert_eq!(
        cloud_model(Author::Kimi, None, none).as_deref(),
        Some(crate::config::KIMI_DEFAULT_MODEL)
    );
    let set =
        |k: &str| (k == crate::config::KIMI_MODEL_ENV).then(|| "accounts/x/models/k9".to_string());
    assert_eq!(
        cloud_model(Author::Kimi, None, set).as_deref(),
        Some("accounts/x/models/k9")
    );
    assert_eq!(
        cloud_model(Author::Kimi, Some("from-entry".into()), set).as_deref(),
        Some("from-entry")
    );
    assert_eq!(cloud_model(Author::Codex, None, set), None);
}

// ---- DJ57: AN `any` RUN PICKS ITS AUTHOR AGAIN AT EVERY ROUND, IN THE CLOUD TOO -------------

/// The Job `job` of run `id` ends asking a question, its branch on origin (so a reply can
/// continue it) and no work to review; its report, `report`, in the Inbox.
fn ask_cloud(r: &Rig, s: &Scratch, id: &str, job: &str, report: &str) {
    let rec = r.svc.get(id).unwrap();
    let n = rec.rounds.len();
    super::cloud_review::push_work(s, &rec.branch, &format!("{job}.txt"), "x\n", "Work", None);
    let rel = format!("Inbox/2026-11-30-{job}-r{n}.md");
    std::fs::create_dir_all(s.notes().join("Inbox")).unwrap();
    std::fs::write(s.notes().join(&rel), report).unwrap();
    r.svc
        .cloud_ended(&CloudEnd {
            job: job.into(),
            status: RunStatus::NeedsYou,
            report_path: Some(rel),
            continued_as: None,
            error: None,
            leaks: Vec::new(),
            no_work: true,
            pull_request: None,
            wants_normal_round: None,
            handoff_checkpoint: None,
            blocked_main_red: None,
        })
        .unwrap();
    assert_eq!(r.svc.get(id).unwrap().status, RunStatus::NeedsYou, "{id}");
}

/// The cloud's hold lifts: the held run's probe, taken at its reset, gets past the limit.
async fn free_cloud_claude(r: &Rig, s: &Scratch, held: &str) {
    let rec = take(r, s, NOW + 3 * HOUR, "job-held-2").await.unwrap();
    assert_eq!(rec.run_id, held);
    r.svc.cloud_ended(&CloudEnd {
        job: "job-held-2".into(),
        status: RunStatus::Reported,
        report_path: None,
        continued_as: None,
        error: None,
        leaks: Vec::new(),
        no_work: true,
        pull_request: None,
        wants_normal_round: None,
        handoff_checkpoint: None,
        blocked_main_red: None,
    });
    assert!(!r.svc.cloud_hold_pass(), "the hold is lifted");
}

/// The prompt the cloud gives the run's current round, with what the previous round reported
/// when the round's author changed.
fn cloud_round_prompt(r: &Rig, s: &Scratch, rec: &RunRecord) -> String {
    let section = r.svc.section_of(&rec.run_id).unwrap();
    dc::record_job_in(
        rec,
        &section,
        &s.notes(),
        dc::MergeDecision::No,
        crate::devjob::Agent::Claude,
        120,
        None,
        &[],
    )
    .unwrap()
    .spec
    .prompt
}

#[tokio::test(start_paused = true)]
async fn a_cloud_any_run_on_codex_goes_back_to_claude_once_claude_is_free() {
    let s = Scratch::new();
    let r = cloud_rig(&s);
    let held = hold_claude(&r, &s).await;
    let b = queued(&r, "b", None, 1);
    let rec = take(&r, &s, NOW + MINUTE, "job-b").await.unwrap();
    assert_eq!(rec.author, Some(Author::Codex));
    assert_eq!(rec.rounds[0].author, Some(Author::Codex));
    assert_eq!(
        rec.rounds[0].author_reason.as_deref(),
        Some("Claude is held in the cloud for the usage limit")
    );
    ask_cloud(&r, &s, &b, "job-b", "Which name, Ada or Grace?\n");
    free_cloud_claude(&r, &s, &held).await;
    r.svc.reply(&b, "Call it Ada.").unwrap();
    let rec = take(&r, &s, NOW + 3 * HOUR + MINUTE, "job-b2")
        .await
        .expect("b's next round is taken");
    assert_eq!(rec.run_id, b);
    assert_eq!(rec.rounds[1].author, Some(Author::Claude));
    assert_eq!(
        rec.rounds[1].author_reason.as_deref(),
        Some("Claude free again")
    );
    assert_eq!(rec.author, None);
    assert_eq!(rec.author_launch, None);
    assert_eq!(rec.overflow, None);
    assert_eq!(served_agent(&rec)["overflow"], Value::Null);
    let (_, env, _) = job_env(&r, &rec);
    assert_eq!(env["AGENT"], "claude");
    assert_eq!(env["MODEL"], "opus");
    assert!(!env.contains_key("CODEX_MODEL"));
    // A fresh Job on a new author: the task, what Codex reported, and the reply.
    let prompt = cloud_round_prompt(&r, &s, &rec);
    assert!(prompt.contains("Which name, Ada or Grace?"), "{prompt}");
    assert!(prompt.contains("Call it Ada."), "{prompt}");
    assert!(
        prompt.find("Which name").unwrap() < prompt.find("Call it Ada.").unwrap(),
        "{prompt}"
    );
}

#[tokio::test(start_paused = true)]
async fn a_cloud_any_run_on_claude_goes_to_codex_when_claude_is_held_at_its_next_round() {
    let s = Scratch::new();
    let r = cloud_rig(&s);
    let a = queued(&r, "a", None, 0);
    let rec = take(&r, &s, NOW, "job-a").await.unwrap();
    assert_eq!(rec.author, None);
    assert_eq!(rec.rounds[0].author, Some(Author::Claude));
    ask_cloud(&r, &s, &a, "job-a", "Which base?\n");
    hold_claude(&r, &s).await;
    r.svc.reply(&a, "Use main.").unwrap();
    let rec = take(&r, &s, NOW + MINUTE, "job-a2")
        .await
        .expect("a goes on Codex rather than waiting");
    assert_eq!(rec.run_id, a);
    assert_eq!(rec.author, Some(Author::Codex));
    assert_eq!(rec.rounds[1].author, Some(Author::Codex));
    assert_eq!(
        rec.rounds[1].author_reason.as_deref(),
        Some("Claude is held in the cloud for the usage limit")
    );
    assert_eq!(
        rec.overflow.as_deref(),
        Some("Claude is held in the cloud for the usage limit")
    );
    let (_, env, _) = job_env(&r, &rec);
    assert_eq!(env["AGENT"], "codex");
    assert_eq!(env["CODEX_MODEL"], "gpt-test");
    let prompt = cloud_round_prompt(&r, &s, &rec);
    assert!(prompt.contains("Which base?"), "{prompt}");
    assert!(prompt.contains("Use main."), "{prompt}");
    // A round on the same author carries no report of its own: only the switch does.
    ask_cloud(&r, &s, &a, "job-a2", "Which branch?\n");
    r.svc.reply(&a, "This one.").unwrap();
    let rec = take(&r, &s, NOW + 2 * MINUTE, "job-a3").await.unwrap();
    assert_eq!(rec.rounds[2].author, Some(Author::Codex));
    assert_eq!(rec.rounds[2].author_reason, None);
    assert!(!cloud_round_prompt(&r, &s, &rec).contains("Which branch?"));
}

#[tokio::test(start_paused = true)]
async fn a_cloud_any_round_with_claude_held_and_no_overflow_agent_waits_as_today() {
    let s = Scratch::new();
    let r = cloud_rig(&s);
    let a = queued(&r, "a", None, 0);
    take(&r, &s, NOW, "job-a").await.unwrap();
    ask_cloud(&r, &s, &a, "job-a", "Which base?\n");
    hold_claude(&r, &s).await;
    r.svc.set_cloud_overflow(Vec::new(), 60);
    r.svc.reply(&a, "Use main.").unwrap();
    assert!(r.svc.take_for_cloud_at(&s.notes(), NOW + MINUTE).is_none());
    let rec = r.svc.get(&a).unwrap();
    assert_eq!(rec.status, RunStatus::Queued);
    assert_eq!(rec.waiting_for.as_deref(), Some(WAITING_CLOUD_LIMIT));
    assert_eq!(rec.author, None);
    assert_eq!(rec.rounds[1].author, None, "not started");
}

#[tokio::test(start_paused = true)]
async fn a_cloud_run_pinned_to_an_agent_never_changes_author() {
    let s = Scratch::new();
    let r = cloud_rig(&s);
    let mut ids = Vec::new();
    for (slug, agent, at) in [("c", "claude", 0), ("x", "codex", 1), ("k", "kimi", 2)] {
        let id = queued(&r, slug, Some(agent), at);
        let job = format!("job-{slug}");
        let rec = take(&r, &s, NOW, &job).await.unwrap();
        assert_eq!(rec.run_id, id);
        ask_cloud(&r, &s, &id, &job, "?\n");
        ids.push(id);
    }
    let held = hold_claude(&r, &s).await;
    for id in &ids {
        r.svc.reply(id, "Go on.").unwrap();
    }
    // Claude held: the Codex and Kimi runs go on as themselves, the Claude run waits.
    let mut taken = Vec::new();
    for job in ["job-2a", "job-2b"] {
        let rec = take(&r, &s, NOW + MINUTE, job).await.unwrap();
        assert_eq!(rec.rounds[1].author, rec.fixed_author(), "{}", rec.run_id);
        assert_eq!(rec.rounds[1].author_reason, None);
        taken.push((rec.run_id.clone(), rec.author));
    }
    taken.sort_by(|x, y| x.0.cmp(&y.0));
    let mut want = vec![
        (ids[1].clone(), Some(Author::Codex)),
        (ids[2].clone(), Some(Author::Kimi)),
    ];
    want.sort_by(|x, y| x.0.cmp(&y.0));
    assert_eq!(taken, want);
    assert!(r.svc.take_for_cloud_at(&s.notes(), NOW + MINUTE).is_none());
    let c = r.svc.get(&ids[0]).unwrap();
    assert_eq!(c.waiting_for.as_deref(), Some(WAITING_CLOUD_LIMIT));
    assert_eq!(c.author, None);
    // Claude free: the Claude run goes on Claude, as itself, with nothing to say.
    free_cloud_claude(&r, &s, &held).await;
    let rec = take(&r, &s, NOW + 3 * HOUR + MINUTE, "job-2c")
        .await
        .unwrap();
    assert_eq!(rec.run_id, ids[0]);
    assert_eq!(rec.rounds[1].author, Some(Author::Claude));
    assert_eq!(rec.rounds[1].author_reason, None);
    assert!(!cloud_round_prompt(&r, &s, &rec).contains("What the previous round reported"));
}

#[tokio::test(start_paused = true)]
async fn the_cloud_reviewer_is_never_the_author_of_the_round_whose_head_it_reviews() {
    let s = Scratch::new();
    let r = cloud_rig_with(&s, &["codex-write"]);
    let a = queued(&r, "a", None, 0);
    take(&r, &s, NOW, "job-a").await.unwrap();
    assert_eq!(
        r.svc.get(&a).unwrap().reviewer_ids(),
        vec!["codex-write".to_string()],
        "a Claude round keeps Codex as its reviewer"
    );
    ask_cloud(&r, &s, &a, "job-a", "Which base?\n");
    hold_claude(&r, &s).await;
    r.svc.reply(&a, "Use main.").unwrap();
    let rec = take(&r, &s, NOW + MINUTE, "job-a2").await.unwrap();
    assert_eq!(rec.author, Some(Author::Codex));
    let rec = r
        .svc
        .cloud_ended(&CloudEnd {
            job: "job-a2".into(),
            status: RunStatus::Reported,
            report_path: None,
            continued_as: None,
            error: None,
            leaks: Vec::new(),
            no_work: false,
            pull_request: None,
            wants_normal_round: None,
            handoff_checkpoint: None,
            blocked_main_red: None,
        })
        .unwrap();
    assert_eq!(rec.status, RunStatus::Reviewing);
    assert!(!rec.reviews.is_empty());
    for v in &rec.reviews {
        assert_ne!(v.reviewer, "codex-write", "{v:?}");
    }
}

#[tokio::test(start_paused = true)]
async fn a_cloud_record_from_before_per_round_authors_gets_its_author_picked_at_its_next_round() {
    let s = Scratch::new();
    let r = cloud_rig(&s);
    let held = hold_claude(&r, &s).await;
    let b = queued(&r, "b", None, 1);
    take(&r, &s, NOW + MINUTE, "job-b").await.unwrap();
    ask_cloud(&r, &s, &b, "job-b", "Which name?\n");
    let dir = r.svc.settings.run_dir(&b);
    let mut v: Value =
        serde_json::from_str(&std::fs::read_to_string(dir.join(RUN_JSON)).unwrap()).unwrap();
    for round in v["rounds"].as_array_mut().unwrap() {
        let o = round.as_object_mut().unwrap();
        o.remove("author");
        o.remove("author_reason");
    }
    assert_eq!(v["author"], "codex");
    std::fs::write(dir.join(RUN_JSON), serde_json::to_vec_pretty(&v).unwrap()).unwrap();
    assert_eq!(r.svc.get(&b).unwrap().rounds[0].author, None);
    free_cloud_claude(&r, &s, &held).await;
    r.svc.reply(&b, "Ada.").unwrap();
    let rec = take(&r, &s, NOW + 3 * HOUR + MINUTE, "job-b2")
        .await
        .unwrap();
    assert_eq!(rec.run_id, b);
    assert_eq!(rec.author, None);
    assert_eq!(rec.rounds[1].author, Some(Author::Claude));
    assert_eq!(
        rec.rounds[1].author_reason.as_deref(),
        Some("Claude free again")
    );
}

#[tokio::test(start_paused = true)]
async fn a_cloud_head_claude_wrote_is_never_reviewed_by_claude_stood_in_for_an_earlier_author() {
    // Codex wrote round 1 (no work) while Claude was held in the cloud, and Claude (the
    // Studio's) stood in for Codex as reviewer. Claude wrote round 2 (the work): Codex, the
    // reviewer asked for, reviews it, never Claude.
    let s = Scratch::new();
    let r = cloud_rig_with(&s, &["codex-write"]);
    let held = hold_claude(&r, &s).await;
    let b = queued(&r, "b", None, 1);
    let rec = take(&r, &s, NOW + MINUTE, "job-b").await.unwrap();
    assert_eq!(rec.author, Some(Author::Codex));
    assert_eq!(rec.reviewer_ids(), vec![CLAUDE_REVIEWER.to_string()]);
    ask_cloud(&r, &s, &b, "job-b", "Which name?\n");
    free_cloud_claude(&r, &s, &held).await;
    r.svc.reply(&b, "Ada.").unwrap();
    let rec = take(&r, &s, NOW + 3 * HOUR + MINUTE, "job-b2")
        .await
        .unwrap();
    assert_eq!(rec.author(), Author::Claude);
    let rec = r
        .svc
        .cloud_ended(&CloudEnd {
            job: "job-b2".into(),
            status: RunStatus::Reported,
            report_path: None,
            continued_as: None,
            error: None,
            leaks: Vec::new(),
            no_work: false,
            pull_request: None,
            wants_normal_round: None,
            handoff_checkpoint: None,
            blocked_main_red: None,
        })
        .unwrap();
    assert_eq!(rec.status, RunStatus::Reviewing);
    let reviewers: Vec<&str> = rec.reviews.iter().map(|v| v.reviewer.as_str()).collect();
    assert_eq!(reviewers, vec!["codex-write"]);
}

#[tokio::test(start_paused = true)]
async fn a_gemini_round_names_no_author_and_a_continuation_keeps_its_rounds_author() {
    let s = Scratch::new();
    let r = cloud_rig(&s);
    let g = queued(&r, "g", Some("gemini"), 0);
    let rec = take(&r, &s, NOW, "job-g").await.unwrap();
    assert_eq!(rec.run_id, g);
    assert_eq!(rec.rounds[0].author, None, "Gemini is no Author");
    let (_, env, _) = job_env(&r, &rec);
    assert_eq!(env["AGENT"], "gemini");
    // A capped Codex Job going on as the next is the same round: its author is recorded.
    hold_claude(&r, &s).await;
    let b = queued(&r, "b", None, 1);
    take(&r, &s, NOW + MINUTE, "job-b").await.unwrap();
    r.svc.cloud_ended(&CloudEnd {
        job: "job-b".into(),
        status: RunStatus::Failed,
        report_path: Some("Inbox/x.md".into()),
        continued_as: Some("job-b-c2".into()),
        error: None,
        leaks: Vec::new(),
        no_work: false,
        pull_request: None,
        wants_normal_round: None,
        handoff_checkpoint: None,
        blocked_main_red: None,
    });
    let rec = r.svc.get(&b).unwrap();
    assert_eq!(rec.rounds.len(), 2);
    assert_eq!(rec.rounds[1].auto.as_deref(), Some(AUTO_CONTINUATION));
    assert_eq!(rec.rounds[1].author, Some(Author::Codex));
    assert_eq!(rec.rounds[1].author_reason, None);
}

#[tokio::test(start_paused = true)]
async fn a_round_put_back_for_a_failed_credential_keeps_no_author_of_the_failed_attempt() {
    let s = Scratch::new();
    let r = cloud_rig(&s);
    let held = hold_claude(&r, &s).await;
    let b = queued(&r, "b", None, 1);
    take(&r, &s, NOW + MINUTE, "job-b").await.unwrap();
    let out = r
        .svc
        .cloud_credential_failed("job-b", Author::Codex, NOW + MINUTE)
        .unwrap()
        .unwrap();
    assert!(out.requeued);
    let rec = r.svc.get(&b).unwrap();
    assert_eq!(rec.rounds[0].author, None);
    assert_eq!(rec.rounds[0].author_reason, None);
    free_cloud_claude(&r, &s, &held).await;
    let rec = take(&r, &s, NOW + 3 * HOUR + MINUTE, "job-b2")
        .await
        .unwrap();
    assert_eq!(rec.run_id, b);
    assert_eq!(rec.rounds.len(), 1);
    assert_eq!(rec.rounds[0].author, Some(Author::Claude));
    assert_eq!(
        rec.rounds[0].author_reason, None,
        "Claude was not held then"
    );
}

#[test]
fn a_switched_cloud_round_is_given_the_previous_rounds_report_only() {
    let s = Scratch::new();
    std::fs::create_dir_all(s.notes().join("Inbox")).unwrap();
    std::fs::write(s.notes().join("Inbox/r1.md"), "Round one's report.\n").unwrap();
    std::fs::write(s.notes().join("Inbox/r2.md"), "Round two's report.\n").unwrap();
    let round = |n: u32, report: Option<&str>, reason: Option<&str>| Round {
        n,
        report_path: report.map(str::to_string),
        author_reason: reason.map(str::to_string),
        ..Round::default()
    };
    let mut rec = RunRecord {
        rounds: vec![
            round(1, Some("Inbox/r1.md"), None),
            round(2, None, None),
            round(3, None, Some("Claude free again")),
        ],
        ..RunRecord::default()
    };
    // Round 2 left no report: round 1's is not passed off as the previous round's.
    assert_eq!(
        crate::hostrun::switched_round_report(&rec, &s.notes()),
        None
    );
    rec.rounds[1].report_path = Some("Inbox/r2.md".into());
    assert_eq!(
        crate::hostrun::switched_round_report(&rec, &s.notes()).as_deref(),
        Some("Round two's report.\n")
    );
    // A round whose author did not change gets none.
    rec.rounds[2].author_reason = None;
    assert_eq!(
        crate::hostrun::switched_round_report(&rec, &s.notes()),
        None
    );
}
