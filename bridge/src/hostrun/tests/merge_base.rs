//! Merging the base early (DJ81): every round starts with the merge of its base branch, and a
//! round that runs for hours on a base that moved is told to merge it again
//! ([`crate::hostrun::mergebase`]). Until then only land rounds merged, so a run of a day met a
//! day of `main` at landing.
//!
//! The clock is the `now` each pass is given: a round is aged by moving its start back, so no
//! test waits.

use super::messages::{cloud_rig, on_cloud_as, steer_rig, SteerCloud};
use super::*;
use crate::hostrun::mainhealth::MainHealth;
use crate::hostrun::mergebase::{
    merge_base_first, steer_due, steer_text, steers_line, with_merge_base_first,
};
use crate::hostrun::sys::{CiVerdict, FailingCheck};

const HOUR: u64 = 60 * 60 * 1000;
/// A commit of the base no clone here has.
const MOVED: &str = "3333333333333333333333333333333333333333";

fn age_round(r: &Rig, id: &str, hours: u64) {
    update_run(&r.svc.settings.run_dir(id), |x| {
        x.round_mut().unwrap().started_at = Some(rfc(now_ms() - hours * HOUR));
        // Not quiet: only the merge is under test.
        x.last_event_at = Some(rfc(now_ms()));
    })
    .unwrap();
}

fn set_base(r: &Rig, sha: &str) {
    lock(&r.forge.heads).insert("o/n main".into(), sha.into());
}

fn red_main(r: &Rig) {
    lock(&r.svc.main_health).insert(
        "o/n".into(),
        MainHealth {
            repo: "o/n".into(),
            branch: "main".into(),
            head: Some(MOVED.into()),
            red: true,
            failing: vec![FailingCheck {
                name: "clippy".into(),
                ..FailingCheck::default()
            }],
            since: Some(rfc(now_ms())),
            pending_head: None,
            checked_at: rfc(now_ms()),
        },
    );
}

async fn pass(r: &Rig) {
    r.svc.pass(now_ms()).await;
    r.svc.merge_steers_settled().await;
}

fn steers(r: &Rig, id: &str) -> Vec<RunMessage> {
    r.svc
        .get(id)
        .unwrap()
        .messages
        .into_iter()
        .filter(|m| m.merge_base)
        .collect()
}

/// A Studio run on `o/n`, its round running for `hours`, its worktree cut from the base's head,
/// which it answers.
async fn studio_run(s: &Scratch, hours: u64) -> (Rig, String, String) {
    vault_fixture(s);
    remote_fixture(s);
    let r = steer_rig(s);
    let id = r.svc.start(free("long")).await.unwrap().run_id;
    let head = git::git(
        &r.svc.settings.run_dir(&id).join(WORKTREE_DIR),
        &["rev-parse", "HEAD"],
    )
    .unwrap()
    .trim()
    .to_string();
    set_base(&r, &head);
    age_round(&r, &id, hours);
    (r, id, head)
}

// ---- EVERY ROUND -------------------------------------------------------------------------------

#[test]
fn the_merge_sentence_goes_first_once_whatever_the_text_already_starts_with() {
    let first = "First run `git fetch origin` and merge `origin/main` into this branch: never \
                 rebase, never force push.";
    assert_eq!(merge_base_first("main"), first);
    assert_eq!(
        with_merge_base_first("Go on.", "main", None),
        format!("{first}\n\nGo on.")
    );
    let once = with_merge_base_first("Go on.", "main", None);
    assert_eq!(with_merge_base_first(&once, "main", None), once);
    // Messages carried into the round follow the sentence, the text its own base.
    assert_eq!(
        with_merge_base_first(&once, "develop", Some("A message.")),
        format!("{first}\n\nA message.\n\nGo on.")
    );
    // A sentence that only opens alike is a text like any other.
    let near = "First run `git fetch origin` and merge `origin/main` by hand.";
    assert_eq!(
        with_merge_base_first(near, "main", None),
        format!("{first}\n\n{near}")
    );
}

#[tokio::test]
async fn every_kind_of_round_starts_with_the_merge_exactly_once() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let r = rig(&s);
    let id = r.svc.start(free("kinds")).await.unwrap().run_id;
    let url = "https://github.com/o/n/pull/7";
    let need = land::LandNeed::Fix(CiVerdict::Red);
    let kinds: Vec<(Option<&str>, String)> = vec![
        (None, "Narrow it to the README.".into()),
        (
            Some(AUTO_REVIEW),
            crate::hostrun::review::handoff_reply(&[], None),
        ),
        (Some(AUTO_LIMIT), CONTINUE_TEXT.into()),
        (Some(AUTO_RESTART), RESTART_TEXT.into()),
        (Some(AUTO_MERGE), merged_text(url, "2026-12-22", "c0ffee")),
        (
            Some(land::AUTO_HANDOFF),
            land::handoff_text("it ran out", "main", None),
        ),
        (
            Some(mainhealth::AUTO_MAIN_GREEN),
            mainhealth::main_green_text("main", &["test".into()]),
        ),
        (Some(AUTO_LAND), land::land_text(need, url, "main", false)),
    ];
    let first = merge_base_first("main");
    let dir = r.svc.settings.run_dir(&id);
    for (auto, text) in kinds {
        update_run(&dir, |x| x.status = RunStatus::Reported).unwrap();
        let rec = r.svc.queue_round_locked(&id, &text, auto).unwrap();
        let got = rec.round().unwrap().text.clone().unwrap();
        assert!(got.starts_with(&format!("{first}\n\n")), "{auto:?}: {got}");
        assert_eq!(
            got.matches("merge `origin/main` into this branch").count(),
            1,
            "{auto:?}: {got}"
        );
        let own = text.strip_prefix(&first).unwrap_or(&text).trim();
        assert!(got.contains(own), "{auto:?} keeps its own text: {got}");
    }
}

#[tokio::test]
async fn a_local_repository_has_no_remote_and_its_rounds_no_merge() {
    let s = Scratch::new();
    vault_fixture(&s);
    let r = rig(&s);
    let id = r
        .svc
        .start(free_in("local/scratch", "loc"))
        .await
        .unwrap()
        .run_id;
    update_run(&r.svc.settings.run_dir(&id), |x| {
        x.status = RunStatus::Reported
    })
    .unwrap();
    let rec = r.svc.reply(&id, "Go on.").unwrap();
    assert_eq!(rec.round().unwrap().text.as_deref(), Some("Go on."));
}

#[tokio::test]
async fn a_round_that_starts_on_a_red_base_keeps_its_note_after_the_merge() {
    let s = Scratch::new();
    let (r, id, _) = studio_run(&s, 0).await;
    red_main(&r);
    finish_round(&r, &id, 0, Some("Done.\n"), "");
    pass(&r).await;
    r.svc.reply_and_pump(&id, "Go on.").await.unwrap();
    let rec = r.svc.get(&id).unwrap();
    assert_eq!(rec.status, RunStatus::Running, "{rec:?}");
    let note = r.svc.main_red_note("o/n").unwrap();
    let given =
        runner::round_input(&r.svc.settings.run_dir(&id), &rec, rec.round().unwrap()).unwrap();
    assert_eq!(
        given,
        format!("{}\n\nGo on.\n\n{note}\n", merge_base_first("main"))
    );
}

// ---- WHILE A ROUND RUNS ------------------------------------------------------------------------

#[tokio::test]
async fn a_long_studio_round_is_told_once_an_interval_and_only_when_the_base_moved() {
    let s = Scratch::new();
    let (r, id, head) = studio_run(&s, 4).await;
    // The branch has the base's head: nothing to merge.
    pass(&r).await;
    assert!(steers(&r, &id).is_empty());
    // It moved.
    set_base(&r, MOVED);
    pass(&r).await;
    let told = steers(&r, &id);
    assert_eq!(told.len(), 1);
    assert_eq!(told[0].text, steer_text("main", None));
    assert_eq!(told[0].channel, mailbox::CHANNEL_TOOL_CALL);
    // The agent's next tool call hands it over, as the bridge's message.
    let dir = r.svc.settings.run_dir(&id);
    let mail = mailbox::messages(&dir.join(mailbox::MAILBOX_DIR));
    assert_eq!(mail.len(), 1);
    assert!(mail[0].1.from_bridge);
    let log = std::fs::read_to_string(dir.join(RUNNER_LOG)).unwrap();
    assert!(
        log.contains("round 1: told the agent to merge origin/main"),
        "{log}"
    );
    // Not again while it waits, however long, nor within the interval once read.
    let set = |delivered: bool, hours: u64| {
        update_run(&dir, |x| {
            for m in x.messages.iter_mut() {
                m.queued_at = rfc(now_ms() - hours * HOUR);
                m.delivered_at = delivered.then(|| rfc(now_ms()));
            }
        })
        .unwrap();
    };
    set(false, 9);
    pass(&r).await;
    assert_eq!(steers(&r, &id).len(), 1);
    set(true, 2);
    pass(&r).await;
    assert_eq!(steers(&r, &id).len(), 1);
    // The interval passed, but the agent merged: the base's head is in its branch.
    set(true, 4);
    set_base(&r, &head);
    pass(&r).await;
    assert_eq!(steers(&r, &id).len(), 1);
    // And moved once more.
    set_base(&r, MOVED);
    pass(&r).await;
    assert_eq!(steers(&r, &id).len(), 2);
}

#[tokio::test]
async fn a_round_younger_than_the_interval_or_with_the_key_at_0_is_not_told() {
    let s = Scratch::new();
    let (r, id, _) = studio_run(&s, 2).await;
    set_base(&r, MOVED);
    pass(&r).await;
    assert!(steers(&r, &id).is_empty(), "2 of 3 hours");
    age_round(&r, &id, 200);
    r.svc.set_merge_base_every_hours(0);
    pass(&r).await;
    assert!(steers(&r, &id).is_empty(), "off");
    r.svc.set_merge_base_every_hours(3);
    pass(&r).await;
    assert_eq!(steers(&r, &id).len(), 1);
}

#[tokio::test]
async fn a_land_round_and_a_local_repository_are_never_told() {
    let s = Scratch::new();
    let (r, id, _) = studio_run(&s, 9).await;
    set_base(&r, MOVED);
    let rec = r.svc.get(&id).unwrap();
    let due = |x: &RunRecord| steer_due(x, 3 * HOUR, now_ms());
    assert!(due(&rec));
    let mut local = rec.clone();
    local.repo = "local/scratch".into();
    assert!(!due(&local));
    let mut land = rec.clone();
    land.round_mut().unwrap().auto = Some(AUTO_LAND.into());
    assert!(!due(&land));
    // Nor the round that carries a land round on.
    land.rounds.push(Round {
        n: 2,
        started_at: rec.round().unwrap().started_at.clone(),
        auto: Some(AUTO_LIMIT.into()),
        ..Round::default()
    });
    assert!(!due(&land));
    update_run(&r.svc.settings.run_dir(&id), |x| {
        x.round_mut().unwrap().auto = Some(AUTO_LAND.into())
    })
    .unwrap();
    pass(&r).await;
    assert!(steers(&r, &id).is_empty());
}

#[tokio::test]
async fn a_message_sent_while_the_base_is_red_carries_its_note() {
    let s = Scratch::new();
    let (r, id, _) = studio_run(&s, 4).await;
    set_base(&r, MOVED);
    red_main(&r);
    let note = r.svc.main_red_note("o/n").unwrap();
    pass(&r).await;
    assert_eq!(steers(&r, &id)[0].text, steer_text("main", Some(&note)));
    assert!(steer_text("main", Some(&note)).ends_with(&note));
}

#[tokio::test]
async fn one_the_round_never_read_is_in_the_report_and_not_repeated_in_the_next_round() {
    let s = Scratch::new();
    let (r, id, _) = studio_run(&s, 4).await;
    set_base(&r, MOVED);
    pass(&r).await;
    r.svc.reply_to(&id, "Skip the docs.").unwrap();
    finish_round(&r, &id, 0, Some("Done.\n"), "");
    pass(&r).await;
    let report =
        std::fs::read_to_string(s.notes().join(format!("Inbox/{}-run-{id}.md", today()))).unwrap();
    // Jeremy's message is the one named undelivered.
    assert!(
        report.contains("UNDELIVERED MESSAGES: 1 message "),
        "{report}"
    );
    let line = steers_line(&r.svc.get(&id).unwrap()).unwrap();
    assert!(
        line.starts_with("Told to merge `origin/main` while it ran: round 1 at "),
        "{line}"
    );
    assert!(line.ends_with("(not read)."), "{line}");
    assert!(report.contains(&line), "{report}");
    let rec = r.svc.reply(&id, "Go on.").unwrap();
    assert_eq!(
        rec.round().unwrap().text.as_deref().unwrap(),
        format!(
            "{}\n\n{}\n\nGo on.",
            merge_base_first("main"),
            mailbox::render("Skip the docs.")
        )
    );
    assert!(steers_line(&rec).unwrap().contains("round 2 merges first"));
    let mail = r.svc.settings.run_dir(&id).join(mailbox::MAILBOX_DIR);
    assert!(mailbox::messages(&mail).is_empty());
}

// ---- ON THE CLOUD ------------------------------------------------------------------------------

#[tokio::test]
async fn a_long_cloud_round_is_told_through_its_config_map_when_what_it_pushed_lacks_the_base() {
    let s = Scratch::new();
    vault_fixture(&s);
    let cloud = Arc::new(SteerCloud::new(crate::devjob::Agent::Claude));
    let r = cloud_rig(&s, cloud.clone());
    let id = on_cloud_as(&r, &s, "c", "job-c", None);
    age_round(&r, &id, 4);
    set_base(&r, MOVED);
    let contains = |b: &str, has: bool| {
        lock(&r.forge.contains).insert(format!("o/n {b}"), has);
    };
    // Nothing pushed yet: no work to conflict.
    pass(&r).await;
    assert!(lock(&cloud.steered).is_empty());
    // Its branch is behind, but its newest checkpoint has the base.
    contains("jesse/c", false);
    contains("jesse/c-wip", true);
    pass(&r).await;
    assert!(lock(&cloud.steered).is_empty());
    // Neither has it.
    contains("jesse/c-wip", false);
    pass(&r).await;
    let sent = lock(&cloud.steered).clone();
    assert_eq!(sent.len(), 1);
    let m = steers(&r, &id).remove(0);
    assert_eq!((&sent[0].0, &sent[0].1), (&id, &m.file_name()));
    let body: mailbox::MailMessage = serde_json::from_str(&sent[0].2).unwrap();
    assert_eq!(body.text, steer_text("main", None));
    assert!(body.from_bridge);
    // The Job caps and continues: the next one's prompt merges first, so it is settled.
    let rec = r
        .svc
        .cloud_ended(&CloudEnd {
            job: "job-c".into(),
            status: RunStatus::Failed,
            report_path: Some("Inbox/x.md".into()),
            continued_as: Some("job-c2".into()),
            error: None,
            leaks: Vec::new(),
            no_work: false,
            pull_request: None,
            wants_normal_round: None,
            handoff_checkpoint: None,
            blocked_main_red: None,
        })
        .unwrap();
    assert!(!rec.messages.iter().any(RunMessage::waiting));
    // Its own hours start with it.
    pass(&r).await;
    assert_eq!(steers(&r, &id).len(), 1);
}

#[tokio::test]
async fn one_the_cloud_refused_is_taken_back_and_tried_again() {
    let s = Scratch::new();
    vault_fixture(&s);
    let cloud = Arc::new(SteerCloud {
        fail: true,
        ..SteerCloud::new(crate::devjob::Agent::Claude)
    });
    let r = cloud_rig(&s, cloud.clone());
    let id = on_cloud_as(&r, &s, "c", "job-c", None);
    age_round(&r, &id, 4);
    set_base(&r, MOVED);
    lock(&r.forge.contains).insert("o/n jesse/c-wip".into(), false);
    for tries in 1..=2 {
        pass(&r).await;
        assert_eq!(lock(&cloud.steered).len(), tries);
        assert!(steers(&r, &id).is_empty(), "not said to have been told");
    }
}

#[test]
fn a_comparison_says_whether_the_branch_has_the_commit() {
    let of = |s: &str| sys::parse_contains(&json!({ "status": s }));
    assert_eq!(of("ahead"), Ok(true));
    assert_eq!(of("identical"), Ok(true));
    assert_eq!(of("behind"), Ok(false));
    assert_eq!(of("diverged"), Ok(false));
    assert!(sys::parse_contains(&json!({})).is_err());
}

#[test]
fn the_key_defaults_to_3_hours_and_0_turns_it_off() {
    let of = |t: &str| {
        crate::devjob::DevJobSettings::from_toml(Some(toml::from_str(t).unwrap()), "/home/u")
    };
    assert_eq!(of("").merge_base_every_hours, 3);
    let off = of("merge_base_every_hours = 0\n");
    assert_eq!(off.merge_base_every_hours, 0);
    assert!(!off.problems(false).iter().any(|p| p.contains("merge_base")));
}
