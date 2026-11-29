//! A failed run settles like a waiting one (0.205.3): a ticked line or a later run of its item
//! closes it, so an archived later run never leaves the failure as the item's current run.

use super::*;
use crate::gateway::InProcessServer;

/// A run of strand item `item` in `status`, created (and finished) `mins` minutes ago.
fn item_run(st: &HostRunSettings, id: &str, status: RunStatus, mins: u64, item: &str) {
    fake_run(st, id, status, Some(now_ms() - mins * 60_000), 1);
    update_run(&st.run_dir(id), |r| {
        r.strand = Some("Gd".into());
        r.item_id = Some(item.into());
        if !status.is_finished() {
            r.finished_at = None;
        }
    })
    .unwrap();
}

fn rec(r: &Rig, id: &str) -> RunRecord {
    r.svc.get(id).unwrap()
}

#[test]
fn a_failed_run_whose_line_is_ticked_is_closed_then_archived() {
    let s = Scratch::new();
    vault_fixture(&s);
    let st = settings(&s);
    // GD6's line is ticked in the fixture.
    item_run(&st, "GD6", RunStatus::Failed, 60, "GD6");
    let r = rig_with(&s, st);
    assert_eq!(
        r.svc.close_settled(now_ms()),
        vec![("GD6".to_string(), CLOSED_ITEM_TICKED.to_string())]
    );
    assert_eq!(
        closed_reason(&r, "GD6").as_deref(),
        Some(CLOSED_ITEM_TICKED)
    );
    assert_eq!(
        r.svc.archive_settled(now_ms()),
        vec![("GD6".to_string(), ARCHIVED_ITEM_TICKED.to_string())]
    );
    assert!(rec(&r, "GD6").is_archived());
    assert_eq!(r.svc.list_json()["counts"]["needs_me"], 0);
}

#[test]
fn a_failed_run_with_a_later_run_of_its_item_is_closed_as_superseded() {
    let s = Scratch::new();
    vault_fixture(&s);
    let st = settings(&s);
    // GD5's line is open. Each failure has a later run: reported, reported and archived,
    // running. GD5 has two later runs and is superseded by the newest.
    item_run(&st, "GD5", RunStatus::Failed, 50, "GD5");
    item_run(&st, "GD5b", RunStatus::Reported, 40, "GD5");
    item_run(&st, "GD9", RunStatus::Failed, 30, "GD9");
    item_run(&st, "GD9b", RunStatus::Reported, 20, "GD9");
    update_run(&st.run_dir("GD9b"), |r| {
        r.archived_at = Some(rfc(now_ms()));
        r.archived_reason = Some(ARCHIVED_ITEM_TICKED.into());
    })
    .unwrap();
    item_run(&st, "GD10", RunStatus::Failed, 15, "GD10");
    item_run(&st, "GD10b", RunStatus::Running, 10, "GD10");
    item_run(&st, "GD5c", RunStatus::Reported, 5, "GD5");
    let r = rig_with(&s, st);
    let mut closed = r.svc.close_settled(now_ms());
    closed.sort();
    assert_eq!(
        closed,
        vec![
            ("GD10".to_string(), superseded_reason("GD10b")),
            ("GD5".to_string(), superseded_reason("GD5c")),
            ("GD9".to_string(), superseded_reason("GD9b")),
        ]
    );
    for id in ["GD5", "GD9", "GD10"] {
        assert_eq!(rec(&r, id).status, RunStatus::Closed, "{id}");
    }
    // The later runs are left as they were.
    assert_eq!(rec(&r, "GD5b").status, RunStatus::Reported);
    assert_eq!(rec(&r, "GD5c").status, RunStatus::Reported);
    assert_eq!(rec(&r, "GD10b").status, RunStatus::Running);
    // Once.
    assert_eq!(r.svc.close_settled(now_ms()), vec![]);
}

#[tokio::test]
async fn starting_a_run_again_closes_an_earlier_failed_run_of_the_item() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let r = rig(&s);
    r.svc.start(item("GD5")).await.unwrap();
    finish_round(&r, "GD5", 1, None, "");
    r.svc.pass(now_ms()).await;
    assert_eq!(rec(&r, "GD5").status, RunStatus::Failed);
    assert_eq!(r.svc.start(again("GD5")).await.unwrap().run_id, "GD5b");
    // Closed by the start itself, before any watcher pass.
    assert_eq!(
        closed_reason(&r, "GD5").as_deref(),
        Some("superseded by GD5b")
    );
}

#[test]
fn a_failed_run_with_no_later_run_and_an_open_line_stays_failed() {
    let s = Scratch::new();
    vault_fixture(&s);
    let st = settings(&s);
    item_run(&st, "GD5", RunStatus::Failed, 60, "GD5");
    // A later run of another item, and an earlier run of the same item, change nothing.
    item_run(&st, "GD9", RunStatus::Reported, 30, "GD9");
    item_run(&st, "GD5a", RunStatus::Reported, 90, "GD5");
    let r = rig_with(&s, st);
    for _ in 0..2 {
        r.svc.close_settled(now_ms());
        r.svc.archive_settled(now_ms());
    }
    let g = rec(&r, "GD5");
    assert_eq!(
        (g.status, g.closed_reason, g.archived_at),
        (RunStatus::Failed, None, None)
    );
    assert_eq!(r.svc.list_json()["counts"]["needs_me"], 1);
}

#[test]
fn a_running_run_is_never_closed_or_archived_by_a_ticked_line_or_a_later_run() {
    let s = Scratch::new();
    vault_fixture(&s);
    let st = settings(&s);
    // GD6 is ticked and has a later run; so has GD5 (open line).
    item_run(&st, "GD6", RunStatus::Running, 60, "GD6");
    item_run(&st, "GD6b", RunStatus::Failed, 30, "GD6");
    item_run(&st, "GD5", RunStatus::Running, 60, "GD5");
    item_run(&st, "GD5b", RunStatus::Reported, 30, "GD5");
    let r = rig_with(&s, st);
    r.svc.close_settled(now_ms());
    r.svc.archive_settled(now_ms());
    for id in ["GD6", "GD5"] {
        let g = rec(&r, id);
        assert_eq!(
            (g.status, g.closed_reason, g.archived_at),
            (RunStatus::Running, None, None),
            "{id}"
        );
    }
    // The ticked line still settles the later failed run.
    assert_eq!(
        closed_reason(&r, "GD6b").as_deref(),
        Some(CLOSED_ITEM_TICKED)
    );
}

// ---- REPORTS ARCHIVED (0.233.0) -------------------------------------------------------------

/// A run in `status`, created an hour ago, of no strand item, whose rounds wrote `reports`
/// (under `Inbox/`). `archived` of them are moved to `Inbox/archive/`; the rest stay.
fn reported_run(s: &Scratch, st: &HostRunSettings, id: &str, status: RunStatus, archived: usize) {
    fake_run(st, id, status, Some(now_ms() - 3_600_000), 1);
    let names = [format!("{id}-1.md"), format!("{id}-2.md")];
    update_run(&st.run_dir(id), |r| {
        r.rounds = names
            .iter()
            .enumerate()
            .map(|(i, n)| Round {
                n: i as u32 + 1,
                report_path: Some(format!("Inbox/{n}")),
                ..Round::default()
            })
            .collect()
    })
    .unwrap();
    let archive = s.notes().join(INBOX_ARCHIVE_DIR);
    std::fs::create_dir_all(&archive).unwrap();
    for (i, n) in names.iter().enumerate() {
        let at = if i < archived {
            archive.join(n)
        } else {
            s.notes().join("Inbox").join(n)
        };
        std::fs::write(at, "x").unwrap();
    }
}

#[test]
fn a_failed_or_interrupted_run_whose_reports_are_all_archived_is_closed_as_report_archived() {
    let s = Scratch::new();
    let st = settings(&s);
    reported_run(&s, &st, "FA", RunStatus::Failed, 2);
    reported_run(&s, &st, "IN", RunStatus::Interrupted, 2);
    // Every report it wrote is filed; its last round ended with none (refused before it ran).
    reported_run(&s, &st, "FN", RunStatus::Failed, 2);
    update_run(&st.run_dir("FN"), |r| {
        r.rounds.push(Round {
            n: 3,
            ..Round::default()
        })
    })
    .unwrap();
    let r = rig_with(&s, st);
    assert_eq!(r.svc.list_json()["counts"]["needs_me"], 3);
    let mut closed = r.svc.close_settled(now_ms());
    closed.sort();
    assert_eq!(
        closed,
        vec![
            ("FA".to_string(), CLOSED_REPORT_ARCHIVED.to_string()),
            ("FN".to_string(), CLOSED_REPORT_ARCHIVED.to_string()),
            ("IN".to_string(), CLOSED_REPORT_ARCHIVED.to_string()),
        ]
    );
    for id in ["FA", "FN", "IN"] {
        let g = rec(&r, id);
        assert_eq!(
            (g.status, g.closed_reason.as_deref()),
            (RunStatus::Closed, Some(CLOSED_REPORT_ARCHIVED)),
            "{id}"
        );
    }
    assert_eq!(r.svc.list_json()["counts"]["needs_me"], 0);
    // Once.
    assert_eq!(r.svc.close_settled(now_ms()), vec![]);
}

#[test]
fn a_failed_run_with_one_report_still_in_the_inbox_is_not_closed() {
    let s = Scratch::new();
    let st = settings(&s);
    reported_run(&s, &st, "FA", RunStatus::Failed, 1);
    reported_run(&s, &st, "IN", RunStatus::Interrupted, 0);
    let r = rig_with(&s, st);
    for _ in 0..2 {
        assert_eq!(r.svc.close_settled(now_ms()), vec![]);
        r.svc.archive_settled(now_ms());
    }
    assert_eq!(rec(&r, "FA").status, RunStatus::Failed);
    assert_eq!(rec(&r, "IN").status, RunStatus::Interrupted);
    assert_eq!(r.svc.list_json()["counts"]["needs_me"], 2);
}

#[test]
fn an_awaiting_merge_or_moving_run_whose_reports_are_all_archived_is_not_closed() {
    let s = Scratch::new();
    let st = settings(&s);
    reported_run(&s, &st, "AM", RunStatus::AwaitingMerge, 2);
    for (id, status) in [
        ("QU", RunStatus::Queued),
        ("RU", RunStatus::Running),
        ("PA", RunStatus::Paused),
        ("RV", RunStatus::Reviewing),
    ] {
        reported_run(&s, &st, id, status, 2);
    }
    // An awaiting merge run of an item with a later run of that item is not superseded either.
    update_run(&st.run_dir("AM"), |r| {
        r.strand = Some("Gd".into());
        r.item_id = Some("GD5".into());
    })
    .unwrap();
    item_run(&st, "GD5b", RunStatus::Reported, 30, "GD5");
    let r = rig_with(&s, st);
    for _ in 0..2 {
        assert_eq!(r.svc.close_settled(now_ms()), vec![]);
        r.svc.archive_settled(now_ms());
    }
    for (id, status) in [
        ("AM", RunStatus::AwaitingMerge),
        ("QU", RunStatus::Queued),
        ("RU", RunStatus::Running),
        ("PA", RunStatus::Paused),
        ("RV", RunStatus::Reviewing),
    ] {
        let g = rec(&r, id);
        assert_eq!(
            (g.status, g.closed_reason, g.archived_at),
            (status, None, None),
            "{id}"
        );
    }
}

// ---- A FREE PROMPT THAT NAMES ITS STRAND ITEM (0.233.0) -------------------------------------

async fn start_free(dj: &devjob::DevJobs, slug: &str, extra: Value) -> Value {
    let mut args = json!({
        "host": "studio",
        "repo": "o/n",
        "prompt": format!("Continue GD5 as {slug}."),
        "branch_slug": slug,
    });
    for (k, v) in extra.as_object().unwrap() {
        args[k] = v.clone();
    }
    dj.call(devjob::TOOL_START, args).await.unwrap()
}

#[tokio::test]
async fn a_free_prompt_naming_its_item_supersedes_the_failed_run_and_is_superseded_in_turn() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let st = settings(&s);
    // GD5's line is open; its earlier run failed.
    item_run(&st, "GD5", RunStatus::Failed, 60, "GD5");
    let r = rig_with(&s, st);
    let dj = studio_tools(&s, &r).await;
    let item = json!({ "strand": "Gd", "item_id": "GD5" });
    let one = start_free(&dj, "gd5-one", item.clone()).await;
    assert_eq!(one["isError"], false, "{one}");
    let g = rec(&r, "s-gd5-one");
    assert_eq!(g.step(), Some(("Gd", "GD5")));
    // The free prompt is what runs, not the line's draft.
    assert_eq!(g.prompt_path, None);
    let section = std::fs::read_to_string(r.svc.settings.run_dir("s-gd5-one").join(SECTION_MD));
    assert_eq!(section.unwrap(), "Continue GD5 as gd5-one.");
    assert_eq!(
        r.svc.close_settled(now_ms()),
        vec![("GD5".to_string(), superseded_reason("s-gd5-one"))]
    );
    // It fails in turn; a later free prompt of the item takes over.
    update_run(&r.svc.settings.run_dir("s-gd5-one"), |x| {
        x.status = RunStatus::Failed
    })
    .unwrap();
    let two = start_free(&dj, "gd5-two", item.clone()).await;
    assert_eq!(two["isError"], false, "{two}");
    assert_eq!(
        r.svc.close_settled(now_ms()),
        vec![("s-gd5-one".to_string(), superseded_reason("s-gd5-two"))]
    );
    assert!(rec(&r, "s-gd5-two").status.is_live());
    // A draft outside its strand line may name the item too.
    let d = dj
        .call(
            devjob::TOOL_START,
            json!({ "host": "studio", "draft": "Projects/drafts/gd6-prompt.md",
                    "strand": "Gd", "item_id": "GD5", "again": true }),
        )
        .await
        .unwrap();
    assert_eq!(d["isError"], false, "{d}");
    assert_eq!(rec(&r, "s-gd6-prompt").step(), Some(("Gd", "GD5")));
}

#[tokio::test]
async fn a_free_prompt_naming_an_item_its_strand_lacks_or_half_an_item_is_refused() {
    let s = Scratch::new();
    vault_fixture(&s);
    remote_fixture(&s);
    let r = rig(&s);
    let dj = studio_tools(&s, &r).await;
    for (extra, words) in [
        (
            json!({ "strand": "Nope", "item_id": "GD5" }),
            "no strand \"Nope\"",
        ),
        (
            json!({ "strand": "Gd", "item_id": "GD404" }),
            "Gd has no line GD404",
        ),
        // GD6's line is ticked: the watcher would close the run at once.
        (
            json!({ "strand": "Gd", "item_id": "GD6" }),
            "GD6 is checked",
        ),
        (json!({ "strand": "Gd" }), "strand and item_id go together"),
        (
            json!({ "item_id": "GD5" }),
            "strand and item_id go together",
        ),
    ] {
        let v = start_free(&dj, "gd5-x", extra.clone()).await;
        assert_eq!(v["isError"], true, "{extra}: {v}");
        let text = v["content"][0]["text"].as_str().unwrap_or_default();
        assert!(text.contains(words), "{extra}: {text}");
    }
    assert!(r.svc.get("s-gd5-x").is_none());
    // An item with a live run takes a free prompt only with again, as a second start does.
    r.svc.start(item("GD5")).await.unwrap();
    let item = json!({ "strand": "Gd", "item_id": "GD5" });
    let v = start_free(&dj, "gd5-y", item.clone()).await;
    assert_eq!(v["isError"], true, "{v}");
    assert!(v.to_string().contains("GD5 is still"), "{v}");
    let mut with_again = item;
    with_again["again"] = json!(true);
    let v = start_free(&dj, "gd5-y", with_again).await;
    assert_eq!(v["isError"], false, "{v}");
    assert_eq!(rec(&r, "s-gd5-y").step(), Some(("Gd", "GD5")));
    // On the cloud the same arguments are accepted, and carry the item.
    let plan = devjob::plan_start(
        serde_json::from_value(json!({
            "host": "cloud", "repo": "o/n", "prompt": "p", "branch_slug": "gd5-c",
            "strand": "Gd", "item_id": "GD5",
        }))
        .unwrap(),
        devjob::Agent::Claude,
    );
    let named = Some(("Gd".to_string(), "GD5".to_string()));
    match plan {
        Ok(devjob::StartPlan::Cloud(c)) => {
            assert!(matches!(c.kind, devjob::CloudKind::Free(_)), "{c:?}");
            assert_eq!(c.item, named);
        }
        other => panic!("{other:?}"),
    }
    let plan = devjob::plan_start(
        serde_json::from_value(json!({
            "host": "cloud", "draft": "Projects/drafts/gd6-prompt.md",
            "strand": "Gd", "item_id": "GD5",
        }))
        .unwrap(),
        devjob::Agent::Claude,
    );
    match plan {
        Ok(devjob::StartPlan::Cloud(c)) => {
            assert!(matches!(c.kind, devjob::CloudKind::Draft { .. }), "{c:?}");
            assert_eq!(c.item, named);
        }
        other => panic!("{other:?}"),
    }
}
