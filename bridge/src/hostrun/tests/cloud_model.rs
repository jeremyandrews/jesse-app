//! Every Claude cloud Job names its model (DJ72): the pool's `[devjob.cloud] model` (Opus by
//! default) when the run has none of its own, resolved when the Job is built, so a run queued
//! before the setting changed, a continuation, an answer and a land round all get the setting
//! in force then. Codex, Kimi and Gemini Jobs get exactly the `MODEL` they always did. Nothing
//! here calls a cluster or an agent; nothing sleeps.

use super::cloud_authors::{cloud_rig, queued};
use super::*;
use crate::devjob::cloud as dc;
use std::collections::BTreeMap;

/// A fixed "now": 2026-12-17 12:00 UTC.
const NOW: u64 = 1_797_508_800_000;

/// A pool's settings with `model` as its Claude model.
fn pool(model: &str) -> dc::CloudSettings {
    dc::CloudSettings {
        model: model.to_string(),
        ..dc::CloudSettings::default()
    }
}

/// The env of the Job `spec` builds as on the pool `s`, by the cloud's own builder.
fn env_of(s: &dc::CloudSettings, run: &dc::CloudRun) -> BTreeMap<String, String> {
    let extras = dc::job_extras(
        s,
        &run.run_id,
        run.merge.clone(),
        run.chain.clone(),
        run.review,
    );
    let job = crate::devjob::build_cloud_job(
        &s.namespace,
        "job",
        "cm",
        "img",
        &run.spec,
        &extras,
        "turn",
    );
    serde_json::to_value(job).unwrap()["spec"]["template"]["spec"]["containers"][0]["env"]
        .as_array()
        .unwrap()
        .iter()
        .map(|e| {
            (
                e["name"].as_str().unwrap().to_string(),
                e["value"].as_str().unwrap_or_default().to_string(),
            )
        })
        .collect()
}

/// The Job the record `rec` executes as now.
fn run_of(r: &Rig, rec: &RunRecord) -> dc::CloudRun {
    let section = r.svc.section_of(&rec.run_id).unwrap();
    dc::record_job(
        rec,
        &section,
        dc::MergeDecision::No,
        crate::devjob::Agent::Claude,
        120,
        None,
        &[],
    )
    .unwrap()
}

/// `MODEL` of the Job `rec` executes as on the pool `s`.
fn model_on(r: &Rig, rec: &RunRecord, s: &dc::CloudSettings) -> String {
    env_of(s, &run_of(r, rec))["MODEL"].clone()
}

/// A queued cloud run with its own `model`.
fn queued_with_model(r: &Rig, slug: &str, model: &str) -> String {
    let mut req = free_in("o/n", slug);
    if let StartKind::Free { model: m, .. } = &mut req.kind {
        *m = Some(model.to_string());
    }
    r.svc
        .create_on(&req, Some(CloudPart::default()))
        .unwrap()
        .run_id
}

/// `rec` with a further round `auto` (`None`: a reply) as its current one.
fn with_round(rec: &RunRecord, auto: Option<&str>) -> RunRecord {
    let mut rec = rec.clone();
    let n = rec.rounds.len() as u32 + 1;
    rec.rounds.push(Round {
        n,
        text: Some("Go on.".into()),
        queued_at: rfc(NOW),
        auto: auto.map(str::to_string),
        ..Round::default()
    });
    rec
}

#[test]
fn a_claude_cloud_run_with_no_model_gets_the_pool_s_model() {
    let s = Scratch::new();
    let r = cloud_rig(&s);
    let id = queued(&r, "plain", Some("claude"), 0);
    let rec = r.svc.get(&id).unwrap();
    assert_eq!(rec.model, None, "started from a line with no devjob-model");
    assert_eq!(model_on(&r, &rec, &dc::CloudSettings::default()), "opus");
    assert_eq!(
        model_on(&r, &rec, &pool("claude-opus-5-5")),
        "claude-opus-5-5"
    );
    // An `any` run that starts on a cloud slot runs Claude: the same.
    let any = queued(&r, "any", None, 1);
    let rec = r.svc.get(&any).unwrap();
    assert_eq!(
        model_on(&r, &rec, &pool("claude-opus-5-5")),
        "claude-opus-5-5"
    );
}

#[test]
fn a_run_s_own_model_wins_over_the_pool_s() {
    let s = Scratch::new();
    let r = cloud_rig(&s);
    let id = queued_with_model(&r, "own", "claude-haiku-5-5");
    let rec = r.svc.get(&id).unwrap();
    assert_eq!(rec.model.as_deref(), Some("claude-haiku-5-5"));
    assert_eq!(
        model_on(&r, &rec, &pool("claude-opus-5-5")),
        "claude-haiku-5-5"
    );
    assert_eq!(
        model_on(&r, &rec, &dc::CloudSettings::default()),
        "claude-haiku-5-5"
    );
}

#[test]
fn codex_kimi_and_gemini_jobs_get_the_model_they_always_did() {
    let s = Scratch::new();
    let r = cloud_rig(&s);
    let s1 = pool("claude-opus-5-5");
    // Codex and Kimi: no MODEL, their author's model in their own env.
    for (agent, env, model) in [
        ("codex", "CODEX_MODEL", "gpt-test"),
        ("kimi", "KIMI_MODEL", "kimi-test"),
    ] {
        let id = queued(&r, agent, Some(agent), 0);
        let rec = r.svc.take_for_cloud_at(&s.notes(), NOW).unwrap();
        assert_eq!(rec.run_id, id);
        let e = env_of(&s1, &run_of(&r, &rec));
        assert_eq!(e["AGENT"], agent);
        assert_eq!(e["MODEL"], "", "{agent}");
        assert_eq!(e[env], model, "{agent}");
        r.svc.cancel(&id).ok();
    }
    // Gemini: its run's own model, else empty, as the cloud always ran it.
    let id = queued(&r, "gem", Some("gemini"), 0);
    let rec = r.svc.get(&id).unwrap();
    assert!(rec.cloud_gemini());
    let e = env_of(&s1, &run_of(&r, &rec));
    assert_eq!(e["AGENT"], "gemini");
    assert_eq!(e["MODEL"], "");
    let mut own = rec.clone();
    own.model = Some("gemini-x".into());
    assert_eq!(env_of(&s1, &run_of(&r, &own))["MODEL"], "gemini-x");
}

#[test]
fn every_job_of_a_run_gets_the_setting_in_force_when_it_is_built() {
    let s = Scratch::new();
    let r = cloud_rig(&s);
    let id = queued(&r, "later", Some("claude"), 0);
    let rec = r.svc.get(&id).unwrap();
    // Queued under one setting, built under another: the one in force at the build.
    let (before, after) = (pool("claude-sonnet-5-5"), pool("claude-opus-5-5"));
    assert_eq!(model_on(&r, &rec, &before), "claude-sonnet-5-5");
    assert_eq!(model_on(&r, &rec, &after), "claude-opus-5-5");
    // A reply, an answer to a review and a land round: each a Job built now.
    for auto in [
        None,
        Some(crate::hostrun::review::AUTO_REVIEW),
        Some(crate::hostrun::land::AUTO_LAND),
    ] {
        let round = with_round(&rec, auto);
        assert_eq!(model_on(&r, &round, &after), "claude-opus-5-5", "{auto:?}");
    }
    // A continuation of a Job a bridge built before the setting existed: its annotation names
    // no model, and its next link gets the setting in force now.
    let old = crate::devjob::SpecAnnotation {
        repo: "o/n".into(),
        agent: "claude".into(),
        model: None,
        author_model: None,
        branch_slug: "later".into(),
        test_command: None,
        timeout_minutes: 120,
    };
    let next =
        crate::devjob::continuation_spec(&old, "Go on.".into(), 30, crate::devjob::Agent::Claude)
            .unwrap();
    let mut cont = run_of(&r, &rec);
    cont.spec = next;
    assert_eq!(env_of(&after, &cont)["MODEL"], "claude-opus-5-5");
    // The Job's annotation keeps the run's own model (none), so the next continuation still
    // reads the setting when it is built rather than freezing this one's.
    let extras = dc::job_extras(&after, &cont.run_id, cont.merge.clone(), None, None);
    let job = serde_json::to_value(crate::devjob::build_cloud_job(
        "jesse-dev",
        "job",
        "cm",
        "img",
        &cont.spec,
        &extras,
        "turn",
    ))
    .unwrap();
    let ann: crate::devjob::SpecAnnotation = serde_json::from_str(
        job["metadata"]["annotations"][crate::devjob::ANN_SPEC]
            .as_str()
            .unwrap(),
    )
    .unwrap();
    assert_eq!(ann.model, None);
    assert_eq!(env_of(&before, &cont)["MODEL"], "claude-sonnet-5-5");
}

#[tokio::test(start_paused = true)]
async fn the_run_record_list_and_status_show_the_model_its_job_was_given() {
    let s = Scratch::new();
    let r = cloud_rig(&s);
    let id = queued(&r, "shown", Some("claude"), 0);
    let rec = r.svc.take_for_cloud_at(&s.notes(), NOW).unwrap();
    assert_eq!(rec.run_id, id);
    r.svc.note_job(&id, "job-shown", "jesse/shown").unwrap();
    r.svc.cloud_job_started(&id).await;
    // What the drain notes once the Job is made: the model the Job was given.
    let run = run_of(&r, &rec);
    let given = dc::cloud_job_model(&run.spec, &pool("claude-opus-5-5").model).unwrap();
    r.svc.note_job_model(&id, &given);
    let rec = r.svc.get(&id).unwrap();
    assert_eq!(
        rec.cloud.as_ref().unwrap().job_model.as_deref(),
        Some("claude-opus-5-5")
    );
    assert_eq!(rec.author_model().as_deref(), Some("claude-opus-5-5"));
    // devjob_list's and devjob_status's author line.
    assert_eq!(
        rec.served_author(),
        (json!("claude"), json!("claude"), json!("claude-opus-5-5"))
    );
    // devjob_status's record, and the Runs JSON.
    let v = run_json_located(&rec, &s.notes());
    assert_eq!(v["model"], "claude-opus-5-5");
    assert_eq!(v["author_model"], "claude-opus-5-5");
    let listed = r.svc.list_json();
    let row = listed["runs"]
        .as_array()
        .unwrap()
        .iter()
        .find(|x| x["run_id"] == id.as_str())
        .unwrap();
    assert_eq!(row["model"], "claude-opus-5-5");
    // A run with its own model shows its own, which is what its Job was given.
    let own = queued_with_model(&r, "own-shown", "claude-haiku-5-5");
    r.svc.note_job_model(&own, "claude-haiku-5-5");
    let rec = r.svc.get(&own).unwrap();
    assert_eq!(run_json(&rec)["model"], "claude-haiku-5-5");
    assert_eq!(rec.served_author().2, json!("claude-haiku-5-5"));
}
