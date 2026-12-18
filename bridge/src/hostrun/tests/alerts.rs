//! Alert runs ([`crate::alerts`]) through the Studio's own launcher: a new firing alert is a free
//! prompt with no strand at its alert's priority, and a resolution reaches a run's prompt only
//! while the run is still queued.

use super::*;
use crate::alerts::{parse_webhook, AlertService, Policy, StudioLauncher};

const FIRING: &str = include_str!("../../../tests/fixtures/alerts/seedbox-firing.json");
const RESOLVED: &str = include_str!("../../../tests/fixtures/alerts/seedbox-resolved.json");

fn intake(r: &Rig, s: &Scratch) -> AlertService {
    AlertService::new(
        Policy {
            repo: "o/n".into(),
            ..Policy::default()
        },
        s.base.join("alert-ledger.json"),
        Arc::new(StudioLauncher(r.svc.clone())),
        None,
    )
}

#[tokio::test]
async fn an_alert_queues_a_studio_run_and_its_resolution_reaches_the_queued_prompt() {
    let s = Scratch::new();
    remote_fixture(&s);
    let mut st = settings(&s);
    // No slot: the run stays queued, as it would behind other runs.
    st.max_concurrent = 0;
    let r = rig_with(&s, st);
    let alerts = intake(&r, &s);
    let now = now_ms();
    let o = alerts
        .handle(parse_webhook(FIRING.as_bytes()).unwrap(), now)
        .await;
    assert_eq!(o[0].decision, "started", "{o:?}");
    let run_id = o[0].run_id.clone().unwrap();
    assert!(
        run_id.starts_with("s-alert-seedbox-sync-failed-"),
        "{run_id}"
    );
    let rec = r.svc.get(&run_id).unwrap();
    assert_eq!(rec.status, RunStatus::Queued);
    assert_eq!(rec.origin, "alert");
    assert_eq!(rec.repo, "o/n");
    assert_eq!(rec.priority, Priority::Normal);
    assert_eq!(rec.strand, None);
    assert!(rec.merges);
    let dir = r.svc.settings.run_dir(&run_id);
    let section = std::fs::read_to_string(dir.join(SECTION_MD)).unwrap();
    assert!(section.starts_with("### Mandate"));
    assert!(section.contains("`SeedboxSyncFailed`"));

    // A second firing while it is queued: held, no second run.
    let mut again = parse_webhook(FIRING.as_bytes()).unwrap();
    again.alerts[0].starts_at = "2026-12-16T09:00:00Z".into();
    let o = alerts.handle(again, now + 1000).await;
    assert_eq!(o[0].decision, "held: the key's run is still live");

    // It resolves while the run waits: the note is added to the prompt the run will get.
    let o = alerts
        .handle(parse_webhook(RESOLVED.as_bytes()).unwrap(), now + 2000)
        .await;
    assert_eq!(o[0].decision, "resolved: added to the queued run's prompt");
    let section = std::fs::read_to_string(dir.join(SECTION_MD)).unwrap();
    assert!(section.ends_with(&crate::alerts::resolution_note(
        "2026-12-16T08:57:40.456Z",
        now + 2000
    )));
    assert_eq!(
        r.svc.runs().len(),
        1,
        "a resolution never starts or cancels a run"
    );
    assert_eq!(r.svc.get(&run_id).unwrap().status, RunStatus::Queued);
}

#[test]
fn a_note_reaches_only_a_run_whose_first_round_has_not_started() {
    let s = Scratch::new();
    let r = rig(&s);
    let id = r.svc.create(&free("note")).unwrap().run_id;
    let dir = r.svc.settings.run_dir(&id);
    assert_eq!(r.svc.add_to_queued_prompt(&id, "\nmore\n"), Ok(true));
    assert!(std::fs::read_to_string(dir.join(SECTION_MD))
        .unwrap()
        .ends_with("Read the README.\nmore\n"));
    // Started: the prompt is rendered, and nothing is added.
    update_run(&dir, |x| {
        x.status = RunStatus::Running;
        x.rounds[0].started_at = Some(rfc(now_ms()));
    })
    .unwrap();
    assert_eq!(r.svc.add_to_queued_prompt(&id, "late"), Ok(false));
    assert!(!std::fs::read_to_string(dir.join(SECTION_MD))
        .unwrap()
        .contains("late"));
    assert_eq!(r.svc.add_to_queued_prompt("no-such-run", "x"), Ok(false));
    assert_eq!(r.svc.add_to_queued_prompt("../x", "x"), Ok(false));
}
