use super::*;
use crate::gateway::InProcessServer;

const HOUR: u64 = 3_600_000;

async fn capped(s: &Scratch) -> (Rig, String, u64) {
    let (r, id, t) = at_the_cap(s).await;
    update_run(&r.svc.settings.run_dir(&id), |x| {
        x.item_text =
            Some("**Fix** [theme](https://example.org) `regions`. Another sentence.".into());
    })
    .unwrap();
    lock(&r.rec.pushes).clear();
    step(&r, t).await;
    (r, id, t)
}

fn attention(r: &Rig, id: &str) -> Value {
    json!(r.svc.get(id).unwrap())["attention"].clone()
}

#[tokio::test(start_paused = true)]
async fn immediate_cap_and_hourly_repeat() {
    let s = Scratch::new();
    let (r, id, t) = capped(&s).await;
    let p = pushes(&r);
    assert_eq!(p.len(), 1);
    assert_eq!(p[0].0, "Run stuck");
    let line = &p[0].1;
    for part in [
        format!("Fix theme regions. ({id})"),
        url(7),
        "4 automatic land rounds".into(),
        "conflicting".into(),
    ] {
        assert!(line.contains(&part), "{line}");
    }
    assert_eq!(line.lines().count(), 1);
    assert!(!line.contains("Another"));
    step(&r, t + HOUR - 1).await;
    assert_eq!(pushes(&r).len(), 1);
    step(&r, t + HOUR).await;
    let p = pushes(&r);
    assert_eq!(p.len(), 2);
    assert_eq!(p[1].0, "Stuck runs");
    assert!(p[1].1.contains("1h"));
}

#[tokio::test(start_paused = true)]
async fn restart_and_shared_digest() {
    let s = Scratch::new();
    let (r, id, t) = capped(&s).await;
    assert_eq!(attention(&r, &id)["last_push_at"], rfc(t));
    let r = rig_wide(&s);
    set_pull(&r, 7, open(CiVerdict::Red));
    step(&r, t + 1000).await;
    assert!(pushes(&r).is_empty());
    let mut ids = vec![];
    for (name, priority) in [
        ("older", Priority::Normal),
        ("high", Priority::High),
        ("urgent", Priority::Urgent),
    ] {
        let other = r
            .svc
            .create_on(&free_in("o/n", name), Some(CloudPart::default()))
            .unwrap()
            .run_id;
        update_run(&r.svc.settings.run_dir(&other), |x| {
            x.status = RunStatus::NeedsYou;
            x.priority = priority;
            x.item_text = Some(format!("Resolve {name}"));
        })
        .unwrap();
        ids.push(other);
    }
    // The new arrivals are alerted at once, together, without the run already alerted.
    step(&r, t + 2000).await;
    let p = pushes(&r);
    assert_eq!(p.len(), 1, "{p:?}");
    assert_eq!(p[0].0, "Run stuck");
    assert_eq!(p[0].1.lines().count(), 3, "{p:?}");
    assert!(!p[0].1.contains(&format!("({id})")), "{p:?}");
    step(&r, t + HOUR - 1).await;
    assert_eq!(pushes(&r).len(), 1);
    step(&r, t + HOUR).await;
    let p = pushes(&r);
    assert_eq!(p.len(), 2, "{p:?}");
    let p = &p[1..];
    assert_eq!(p[0].0, "Stuck runs");
    let lines: Vec<_> = p[0].1.lines().collect();
    assert_eq!(lines.len(), 4);
    for (line, key) in lines.iter().zip([&ids[2], &ids[1], &id, &ids[0]]) {
        assert!(line.contains(&format!("({key})")), "{lines:?}");
    }
}

#[tokio::test(start_paused = true)]
async fn reply_stays_visible_until_merge_or_close() {
    for state in [PrState::Merged, PrState::Closed] {
        let s = Scratch::new();
        let (r, id, t) = capped(&s).await;
        r.svc.reply(&id, "try again").unwrap();
        step(&r, t + HOUR).await;
        let p = pushes(&r);
        assert_eq!(p.len(), 2);
        assert!(p[1].1.contains("queued") && p[1].1.contains(&url(7)));
        set_pull(&r, 7, pull(state, CiVerdict::Green, Mergeable::Mergeable));
        step(&r, t + 2 * HOUR).await;
        assert!(attention(&r, &id).is_null());
        assert_eq!(pushes(&r).len(), 2);
    }
}

#[tokio::test(start_paused = true)]
async fn settled_cap_stays_silent() {
    for action in ["close", "archive", "tick", "supersede"] {
        let s = Scratch::new();
        let (r, id, t) = capped(&s).await;
        assert!(attention(&r, &id).is_object());
        match action {
            "close" => {
                r.svc.close(&id, None).unwrap();
            }
            "archive" => {
                r.svc.archive(&id).unwrap();
            }
            _ => {
                update_run(&r.svc.settings.run_dir(&id), |x| {
                    x.strand = Some("Gd".into());
                    x.item_id = Some(if action == "tick" { "GD6" } else { "GD5" }.into());
                })
                .unwrap();
                if action == "supersede" {
                    let newer = r
                        .svc
                        .create_on(&free_in("o/n", "next"), Some(CloudPart::default()))
                        .unwrap();
                    update_run(&r.svc.settings.run_dir(&newer.run_id), |x| {
                        x.strand = Some("Gd".into());
                        x.item_id = Some("GD5".into());
                        x.created_at = rfc(t + 1);
                    })
                    .unwrap();
                }
            }
        }
        step(&r, t + HOUR).await;
        assert!(attention(&r, &id).is_null(), "{action}");
        assert_eq!(pushes(&r).len(), 1);
    }
}

#[tokio::test(start_paused = true)]
async fn ordinary_question_repeats_until_reply() {
    let s = Scratch::new();
    remote_fixture(&s);
    vault_fixture(&s);
    let r = rig(&s);
    r.svc.start(item("GD5")).await.unwrap();
    finish_round(&r, "GD5", 0, Some("NEEDS YOU: which account?\n"), "");
    let t = now_ms();
    step(&r, t).await;
    assert_eq!(pushes(&r).len(), 1);
    assert_eq!(pushes(&r)[0].0, "Run stuck");
    assert!(pushes(&r)[0].1.contains("which account?"));
    step(&r, t + HOUR).await;
    assert_eq!(pushes(&r).len(), 2);
    r.svc.reply("GD5", "first").unwrap();
    assert!(attention(&r, "GD5").is_null());
}

#[tokio::test(start_paused = true)]
async fn failures_explain_work_until_continued() {
    for status in [RunStatus::Failed, RunStatus::Interrupted] {
        let s = Scratch::new();
        let (r, id) = red_cloud_run(&s, None).await;
        update_run(&r.svc.settings.run_dir(&id), |x| {
            x.status = status;
            x.landing = None;
            x.merges = Default::default();
            x.error = Some("worker stopped".into());
            x.item_text = Some(x.branch.clone());
        })
        .unwrap();
        lock(&r.rec.pushes).clear();
        step(&r, now_ms()).await;
        let p = pushes(&r);
        assert_eq!(p.len(), 1);
        assert!(
            p[0].1.contains("worker stopped") && p[0].1.contains("saved"),
            "{p:?}"
        );
        assert!(!p[0].1.contains("jesse/red"));
        r.svc.reply(&id, "continue").unwrap();
        assert!(attention(&r, &id).is_null());
    }
}

#[tokio::test(start_paused = true)]
async fn only_stalled_work_alerts() {
    let s = Scratch::new();
    remote_fixture(&s);
    vault_fixture(&s);
    let r = rig(&s);
    r.svc.start(item("GD5")).await.unwrap();
    let queued = r
        .svc
        .create_on(&free_in("o/n", "waiting"), Some(CloudPart::default()))
        .unwrap();
    let t = now_ms();
    update_run(&r.svc.settings.run_dir("GD5"), |x| {
        x.last_event_at = Some(rfc(t))
    })
    .unwrap();
    step(&r, t + HOUR - 1).await;
    assert!(pushes(&r).is_empty());
    step(&r, t + HOUR).await;
    assert_eq!(pushes(&r).len(), 1);
    assert!(attention(&r, "GD5").is_object());
    assert!(attention(&r, &queued.run_id).is_null());
}

#[tokio::test(start_paused = true)]
async fn sweep_contract() {
    let s = Scratch::new();
    let (r, id, t) = capped(&s).await;
    let dj = studio_tools(&s, &r).await;
    let list = tool_text(&dj.call(devjob::TOOL_LIST, json!({})).await.unwrap());
    let stuck = list["stuck"].as_array().unwrap();
    assert_eq!(stuck.len(), 1);
    let v = &stuck[0];
    assert_eq!(v["run_id"], id);
    assert!(v.get("item_id").is_some());
    assert_eq!(v["title"], "Fix theme regions.");
    assert_eq!(v["status"], "needs_you");
    assert_eq!(v["host"], "cloud");
    assert_eq!(v["priority"], "normal");
    assert_eq!(v["pull_request_url"], url(7));
    assert_eq!(v["round_live"], false);
    assert_eq!(v["since"], rfc(t));
    assert!(v["age_ms"].is_number());
    assert_eq!(v["last_push_at"], rfc(t));
    let status = tool_text(
        &dj.call(devjob::TOOL_STATUS, json!({"job_name":id}))
            .await
            .unwrap(),
    );
    assert_eq!(status["attention"]["reason"], v["reason"]);
    assert!(v["reason"]
        .as_str()
        .unwrap()
        .contains("4 automatic land rounds"));
}

#[tokio::test(start_paused = true)]
async fn requested_review_preserves_question_and_clock() {
    let s = Scratch::new();
    let r = rig(&s);
    let t = now_ms();
    fake_run(&r.svc.settings, "ASK", RunStatus::NeedsYou, Some(t), 1);
    r.svc.alert_now(t).await;
    let before = attention(&r, "ASK");
    let dir = r.svc.settings.run_dir("ASK");
    update_run(&dir, |x| {
        x.status = RunStatus::Reviewing;
        x.reviews.push(Review {
            origin: crate::hostrun::review::ORIGIN_REQUEST.into(),
            prior_status: Some(RunStatus::NeedsYou),
            ..Default::default()
        });
    })
    .unwrap();
    r.svc.alert_now(t + 1).await;
    assert_eq!(attention(&r, "ASK"), before);
    update_run(&dir, |x| x.status = RunStatus::NeedsYou).unwrap();
    r.svc.alert_now(t + 2).await;
    assert_eq!(pushes(&r).len(), 1);
}

#[tokio::test(start_paused = true)]
async fn stalled_then_interrupted_keeps_clock_and_reports_the_save() {
    let s = Scratch::new();
    remote_fixture(&s);
    vault_fixture(&s);
    let r = rig_with(&s, no_auto_resume(&s));
    r.svc.start(item("GD5")).await.unwrap();
    let t = now_ms() + HOUR + 1000;
    step(&r, t).await;
    r.launcher.gone("GD5");
    step(&r, t + 1000).await;
    let a = attention(&r, "GD5");
    assert_eq!(a["last_push_at"], rfc(t));
    let reason = a["reason"].as_str().unwrap();
    assert!(
        reason.contains("interrupted") && reason.contains("saved"),
        "{reason}"
    );
    assert_eq!(pushes(&r).len(), 1);
}

#[tokio::test(start_paused = true)]
async fn a_new_failure_after_an_archived_failure_is_visible() {
    let s = Scratch::new();
    remote_fixture(&s);
    vault_fixture(&s);
    let r = rig(&s);
    r.svc.start(item("GD5")).await.unwrap();
    for n in 1..=2 {
        finish_round(&r, "GD5", 1, Some("Build failed.\n"), "");
        step(&r, now_ms()).await;
        assert_eq!(r.svc.get("GD5").unwrap().status, RunStatus::Failed);
        assert!(attention(&r, "GD5").is_object());
        assert_eq!(pushes(&r).len(), n);
        if n == 1 {
            r.svc.archive("GD5").unwrap();
            r.svc.reply_and_pump("GD5", "retry").await.unwrap();
        }
    }
}

#[tokio::test(start_paused = true)]
async fn long_errors_fit_one_push_and_keep_every_pull() {
    let s = Scratch::new();
    let r = rig(&s);
    let t = now_ms();
    for n in 1..=12 {
        let id = format!("ERR{n}");
        fake_run(&r.svc.settings, &id, RunStatus::Failed, Some(t), 1);
        update_run(&r.svc.settings.run_dir(&id), |x| {
            x.item_text = Some("Check the theme ".repeat(20));
            x.error = Some("worker stopped 🦀 ".repeat(500));
            x.landing = Some(Landing {
                url: url(n),
                ..Default::default()
            });
        })
        .unwrap();
    }
    r.svc.alert_now(t).await;
    let p = pushes(&r);
    assert_eq!(p.len(), 1);
    let (title, body, id) = &p[0];
    assert!(devjob::build_devjob_payload(title, body, id).len() <= 4050);
    for n in 1..=12 {
        assert!(
            body.contains(&format!("(ERR{n})")) && body.contains(&url(n)),
            "{body}"
        );
    }
}

#[tokio::test(start_paused = true)]
async fn only_successfully_stamped_records_are_pushed() {
    use std::os::unix::fs::PermissionsExt;
    let s = Scratch::new();
    let r = rig(&s);
    let t = now_ms();
    for id in ["FIRST", "SECOND"] {
        fake_run(&r.svc.settings, id, RunStatus::NeedsYou, Some(t), 1);
    }
    let dir = r.svc.settings.run_dir("SECOND");
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o555)).unwrap();
    r.svc.alert_now(t).await;
    std::fs::set_permissions(&dir, std::fs::Permissions::from_mode(0o755)).unwrap();
    assert_eq!(pushes(&r).len(), 1);
    assert!(!pushes(&r)[0].1.contains("SECOND"));
    r.svc.close("FIRST", None).unwrap();
    let restarted = rig(&s);
    restarted.svc.alert_now(t + 1).await;
    assert_eq!(pushes(&restarted).len(), 1);
    assert!(pushes(&restarted)[0].1.contains("SECOND"));
}

#[tokio::test(start_paused = true)]
async fn open_cap_does_not_age_out_after_a_reply_reports() {
    let s = Scratch::new();
    let (r, id, t) = capped(&s).await;
    r.svc.reply(&id, "try again").unwrap();
    run_round(&r, &s, &id, 7);
    let rec = r.svc.get(&id).unwrap();
    assert_eq!(rec.status, RunStatus::Reported);
    assert_eq!(
        r.svc
            .auto_archive_reason(&rec, t + (AUTO_ARCHIVE_AFTER_DAYS + 1) * DAY_MS),
        None
    );
}

#[tokio::test(start_paused = true)]
async fn old_caps_are_checked_before_pushing_and_do_not_reappear() {
    let s = Scratch::new();
    let r = rig(&s);
    let t = now_ms();
    for (n, state) in [(7, PrState::Open), (8, PrState::Merged)] {
        let id = format!("OLD{n}");
        fake_run(&r.svc.settings, &id, RunStatus::NeedsYou, Some(t - HOUR), 1);
        update_run(&r.svc.settings.run_dir(&id), |x| {
            x.item_text = Some("**Check** the dashboard".into());
            x.landing = Some(Landing {
                url: url(n),
                checked_at: Some(rfc(t - HOUR)),
                capped_at_round: Some(0),
                stopped: Some(land::land_cap_line(&url(n), "red")),
                ..Default::default()
            });
        })
        .unwrap();
        set_pull(&r, n, pull(state, CiVerdict::Red, Mergeable::Mergeable));
    }
    step(&r, t).await;
    assert_eq!(pushes(&r).len(), 1);
    assert!(pushes(&r)[0].1.contains("OLD7"));
    assert!(!pushes(&r)[0].1.contains("OLD8"));
    set_pull(
        &r,
        7,
        pull(PrState::Merged, CiVerdict::Green, Mergeable::Mergeable),
    );
    step(&r, t + HOUR).await;
    step(&r, t + 2 * HOUR).await;
    assert_eq!(pushes(&r).len(), 1);
    assert!(attention(&r, "OLD7").is_null());
}

#[tokio::test(start_paused = true)]
async fn a_newly_stuck_run_alerts_at_once_beside_an_older_one() {
    let s = Scratch::new();
    let r = rig(&s);
    let t = now_ms();
    fake_run(&r.svc.settings, "OLD", RunStatus::NeedsYou, Some(t), 1);
    r.svc.alert_now(t).await;
    assert_eq!(pushes(&r).len(), 1);
    fake_run(&r.svc.settings, "NEW", RunStatus::NeedsYou, Some(t), 1);
    r.svc.alert_now(t + 600_000).await;
    let p = pushes(&r);
    assert_eq!(p.len(), 2, "{p:?}");
    assert_eq!(p[1].0, "Run stuck");
    assert!(
        p[1].1.contains("(NEW)") && !p[1].1.contains("(OLD)"),
        "{p:?}"
    );
    // The shared hourly clock is the older run's, unchanged.
    r.svc.alert_now(t + 1_200_000).await;
    assert_eq!(pushes(&r).len(), 2);
    assert_eq!(attention(&r, "NEW")["cadence_at"], rfc(t));
    // Work going live again ends the episode; the next question is a new one, alerted at once.
    update_run(&r.svc.settings.run_dir("NEW"), |x| {
        x.status = RunStatus::Queued;
    })
    .unwrap();
    r.svc.alert_now(t + 1_500_000).await;
    assert!(attention(&r, "NEW").is_null());
    assert_eq!(pushes(&r).len(), 2);
    update_run(&r.svc.settings.run_dir("NEW"), |x| {
        x.status = RunStatus::NeedsYou;
    })
    .unwrap();
    r.svc.alert_now(t + 1_800_000).await;
    let p = pushes(&r);
    assert_eq!(p.len(), 3, "{p:?}");
    assert_eq!(p[2].0, "Run stuck");
    assert!(
        p[2].1.contains("(NEW)") && !p[2].1.contains("(OLD)"),
        "{p:?}"
    );
    r.svc.alert_now(t + HOUR - 1).await;
    assert_eq!(pushes(&r).len(), 3);
}

#[tokio::test(start_paused = true)]
async fn a_new_question_after_the_cap_replaces_the_cap_line() {
    let s = Scratch::new();
    let (r, id, t) = capped(&s).await;
    assert_eq!(pushes(&r).len(), 1);
    r.svc.reply(&id, "rebase it by hand").unwrap();
    let taken = r.svc.take_for_cloud(&s.notes()).unwrap();
    assert_eq!(taken.run_id, id);
    let job = format!("job-{id}-{}", taken.rounds.len());
    r.svc.note_job(&id, &job, &taken.branch).unwrap();
    let rel = format!("Inbox/2026-12-09-{id}-reply.md");
    std::fs::create_dir_all(s.notes().join("Inbox")).unwrap();
    std::fs::write(
        s.notes().join(&rel),
        "NEEDS YOU: which base branch should the rebase use?\n",
    )
    .unwrap();
    let end = CloudEnd {
        job,
        status: RunStatus::NeedsYou,
        report_path: Some(rel),
        continued_as: None,
        error: None,
        leaks: Vec::new(),
        no_work: false,
        pull_request: Some(url(7)),
        wants_normal_round: None,
        handoff_checkpoint: None,
        blocked_main_red: None,
    };
    r.svc.cloud_ended(&end).unwrap();
    step(&r, t + 600_000).await;
    let p = pushes(&r);
    assert_eq!(p.len(), 2, "{p:?}");
    assert_eq!(p[1].0, "Run stuck");
    assert!(
        p[1].1.contains("which base branch") && p[1].1.contains(&url(7)),
        "{p:?}"
    );
    let a = attention(&r, &id);
    assert!(a["reason"].as_str().unwrap().contains("which base branch"));
    step(&r, t + HOUR).await;
    let p = pushes(&r);
    assert_eq!(p.len(), 3, "{p:?}");
    assert_eq!(p[2].0, "Stuck runs");
    assert!(
        p[2].1.contains("which base branch") && !p[2].1.contains("4 automatic land rounds"),
        "{p:?}"
    );
    // Still the pull request's alert: it ends when the pull request merges.
    set_pull(
        &r,
        7,
        pull(PrState::Merged, CiVerdict::Green, Mergeable::Mergeable),
    );
    step(&r, t + 2 * HOUR).await;
    assert!(attention(&r, &id).is_null());
}

#[tokio::test(start_paused = true)]
async fn runs_interrupted_in_one_scan_share_one_alert() {
    let s = Scratch::new();
    remote_fixture(&s);
    vault_fixture(&s);
    let mut st = no_auto_resume(&s);
    st.max_concurrent = 2;
    st.max_per_repo = 2;
    let r = rig_with(&s, st);
    r.svc.start(item("GD5")).await.unwrap();
    let other = r.svc.start(free_in("o/n", "other")).await.unwrap().run_id;
    let t = now_ms() + 1000;
    step(&r, t).await;
    for id in ["GD5", other.as_str()] {
        assert_eq!(r.svc.get(id).unwrap().status, RunStatus::Running, "{id}");
        r.launcher.gone(id);
    }
    lock(&r.rec.pushes).clear();
    step(&r, t + INTERRUPT_SETTLE_MS).await;
    let p = pushes(&r);
    assert_eq!(p.len(), 1, "{p:?}");
    assert_eq!(p[0].0, "Run stuck");
    assert!(
        p[0].1.contains("(GD5)") && p[0].1.contains(&format!("({other})")),
        "{p:?}"
    );
}
