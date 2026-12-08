//! The ticker with an injected clock and a fake push sink, and the two notification routes.

use super::*;
use crate::reminders::{build_reminder, CreateRequest, Recurrence, ReminderState};
use chrono::{TimeZone, Timelike};

fn rome() -> SchedulerZone {
    SchedulerZone::Named(chrono_tz::Europe::Rome)
}

fn utc(y: i32, mo: u32, d: u32, h: u32, mi: u32, s: u32) -> DateTime<Utc> {
    Utc.with_ymd_and_hms(y, mo, d, h, mi, s).unwrap()
}

/// Tuesday 10 November 2026, 09:00 in Rome.
fn created() -> DateTime<Utc> {
    utc(2026, 11, 10, 8, 0, 0)
}

/// A sink that records every payload, or fails every send.
#[derive(Default)]
struct FakeSink {
    sent: Mutex<Vec<Value>>,
    fail: bool,
}

impl ReminderSink for FakeSink {
    fn send(
        &self,
        payload: Vec<u8>,
    ) -> Pin<Box<dyn Future<Output = Result<(), String>> + Send + '_>> {
        Box::pin(async move {
            self.sent
                .lock_ok()
                .push(serde_json::from_slice(&payload).unwrap());
            if self.fail {
                Err("apns status 500".into())
            } else {
                Ok(())
            }
        })
    }
}

impl FakeSink {
    fn bodies(&self) -> Vec<String> {
        self.sent
            .lock_ok()
            .iter()
            .map(|p| p["aps"]["alert"]["body"].as_str().unwrap().to_string())
            .collect()
    }
}

fn scratch_store() -> (PathBuf, ReminderStore) {
    let dir = std::env::temp_dir().join(format!("jesse-remindersvc-{}", random_hex()));
    let store = ReminderStore::in_state_dir(&dir);
    (dir, store)
}

fn add(store: &ReminderStore, text: &str, at: &str, recurrence: Option<Value>) -> String {
    let recurrence = recurrence.map(|v| Recurrence::from_json(&v).unwrap());
    store
        .update(|f| {
            let r = build_reminder(
                &CreateRequest {
                    text: text.into(),
                    at: at.into(),
                    recurrence,
                    zone: None,
                },
                f.fresh_id(),
                created(),
                &rome(),
            )
            .unwrap();
            let id = r.id.clone();
            f.reminders.push(r);
            id
        })
        .unwrap()
}

async fn tick_at(store: &ReminderStore, now: DateTime<Utc>, sink: &FakeSink) -> TickOutcome {
    run_tick(store, now, rome(), sink).await.unwrap()
}

#[tokio::test]
async fn fires_once_at_the_minute() {
    let (dir, store) = scratch_store();
    let id = add(&store, "start the pancakes", "2026-11-10T10:00", None);
    let sink = FakeSink::default();
    tick_at(&store, utc(2026, 11, 10, 8, 59, 30), &sink).await;
    assert!(sink.sent.lock_ok().is_empty());
    tick_at(&store, utc(2026, 11, 10, 9, 0, 10), &sink).await;
    tick_at(&store, utc(2026, 11, 10, 9, 0, 40), &sink).await;
    tick_at(&store, utc(2026, 11, 10, 9, 1, 10), &sink).await;
    let sent = sink.sent.lock_ok().clone();
    assert_eq!(sent.len(), 1, "{sent:?}");
    assert_eq!(
        sent[0],
        json!({
            "aps": {
                "alert": {"title": "Reminder", "body": "start the pancakes"},
                "sound": "default",
                "interruption-level": "time-sensitive",
                "category": "JESSE_REMINDER",
            },
            "reminder_id": id,
        })
    );
    let r = store.load().unwrap().reminders[0].clone();
    assert_eq!(r.display_state(), "fired");
    let _ = std::fs::remove_dir_all(dir);
}

/// The decision is written before the push goes out. A process that dies between the two (here:
/// the store is updated by the tick and the sends never happen) restarts with the occurrence
/// already recorded, so the next ticks, from a fresh store handle, send nothing.
#[tokio::test]
async fn a_restart_mid_tick_does_not_double_fire() {
    let (dir, store) = scratch_store();
    add(
        &store,
        "take the bins out",
        "2026-11-10T10:00",
        Some(json!("daily")),
    );
    let at = utc(2026, 11, 10, 9, 0, 5);
    let decided = store
        .update(|f| crate::reminders::tick(f, at, &rome()))
        .unwrap();
    assert_eq!(decided.fires.len(), 1);
    // "Crash": nothing was sent. Restart with a new handle on the same file.
    let restarted = ReminderStore::new(store.path().to_path_buf());
    let sink = FakeSink::default();
    tick_at(&restarted, at, &sink).await;
    tick_at(&restarted, at + chrono::Duration::seconds(30), &sink).await;
    assert!(sink.sent.lock_ok().is_empty());
    let r = restarted.load().unwrap().reminders[0].clone();
    assert_eq!(r.fired_count, 1);
    assert_eq!(r.next_fire, Some(utc(2026, 11, 11, 9, 0, 0)));
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn two_hours_down_fires_late_with_the_suffix() {
    let (dir, store) = scratch_store();
    add(&store, "start the pancakes", "2026-11-10T10:00", None);
    let sink = FakeSink::default();
    tick_at(&store, utc(2026, 11, 10, 11, 0, 0), &sink).await;
    assert_eq!(sink.bodies(), vec!["start the pancakes (late: due 10:00)"]);
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn eight_hours_down_marks_missed_and_sends_one_summary() {
    let (dir, store) = scratch_store();
    let a = add(&store, "start the pancakes", "2026-11-10T10:00", None);
    let b = add(&store, "call the plumber", "2026-11-10T10:30", None);
    let c = add(
        &store,
        "water the plants",
        "2026-11-10T10:15",
        Some(json!("daily")),
    );
    let sink = FakeSink::default();
    tick_at(&store, utc(2026, 11, 10, 17, 0, 0), &sink).await;
    let sent = sink.sent.lock_ok().clone();
    assert_eq!(sent.len(), 1, "ONE summary push: {sent:?}");
    assert_eq!(sent[0]["outcome"], "reminders-missed");
    assert_eq!(sent[0]["aps"]["alert"]["title"], "3 missed reminders");
    let body = sent[0]["aps"]["alert"]["body"].as_str().unwrap();
    for part in [
        "start the pancakes (due 10:00)",
        "water the plants (due 10:15)",
        "call the plumber (due 10:30)",
    ] {
        assert!(body.contains(part), "{body}");
    }
    let file = store.load().unwrap();
    assert_eq!(file.get(&a).unwrap().state, ReminderState::Missed);
    assert_eq!(file.get(&b).unwrap().state, ReminderState::Missed);
    // The series is not over: it missed one occurrence and waits for tomorrow's.
    let series = file.get(&c).unwrap();
    assert_eq!(series.state, ReminderState::Active);
    assert_eq!(series.missed_count, 1);
    assert_eq!(series.next_fire, Some(utc(2026, 11, 11, 9, 15, 0)));
    // And nothing more goes out on the next tick.
    tick_at(&store, utc(2026, 11, 10, 17, 0, 30), &sink).await;
    assert_eq!(sink.sent.lock_ok().len(), 1);
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn a_repeating_reminder_advances_after_firing_and_fires_once_per_catch_up() {
    let (dir, store) = scratch_store();
    let id = add(
        &store,
        "take the bins out",
        "07:30",
        Some(json!("weekdays")),
    );
    let sink = FakeSink::default();
    // Wednesday 11 November 07:30 Rome.
    tick_at(&store, utc(2026, 11, 11, 6, 30, 0), &sink).await;
    let r = store.load().unwrap().get(&id).unwrap().clone();
    assert_eq!(r.fired_count, 1);
    assert_eq!(r.next_fire, Some(utc(2026, 11, 12, 6, 30, 0)));
    // Down from Wednesday until Friday 09:00: Thursday's and Friday's occurrences both passed.
    // One push, for Friday's, late; Thursday's is skipped; next is Monday.
    tick_at(&store, utc(2026, 11, 13, 8, 0, 0), &sink).await;
    assert_eq!(
        sink.bodies(),
        vec!["take the bins out", "take the bins out (late: due 07:30)"]
    );
    let r = store.load().unwrap().get(&id).unwrap().clone();
    assert_eq!(r.fired_count, 2);
    assert_eq!(r.missed_count, 1);
    assert_eq!(r.next_fire, Some(utc(2026, 11, 16, 6, 30, 0)));
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn a_push_failure_leaves_the_store_valid() {
    let (dir, store) = scratch_store();
    let id = add(&store, "start the pancakes", "2026-11-10T10:00", None);
    let failing = FakeSink {
        fail: true,
        ..FakeSink::default()
    };
    let out = tick_at(&store, utc(2026, 11, 10, 9, 0, 0), &failing).await;
    assert_eq!(out.fires.len(), 1);
    assert_eq!(failing.sent.lock_ok().len(), 1, "the send was attempted");
    // The file still parses, says the occurrence fired, and is never re-fired.
    let file = store.load().unwrap();
    assert_eq!(file.get(&id).unwrap().display_state(), "fired");
    let ok = FakeSink::default();
    tick_at(&store, utc(2026, 11, 10, 9, 0, 30), &ok).await;
    assert!(ok.sent.lock_ok().is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

#[test]
fn a_corrupt_store_sends_nothing() {
    let rt = tokio::runtime::Runtime::new().unwrap();
    let (dir, store) = scratch_store();
    std::fs::create_dir_all(&dir).unwrap();
    std::fs::write(store.path(), b"[[[").unwrap();
    let sink = FakeSink::default();
    let err = rt
        .block_on(run_tick(&store, created(), rome(), &sink))
        .unwrap_err();
    assert!(err.contains("does not parse"));
    assert!(sink.sent.lock_ok().is_empty());
    assert_eq!(std::fs::read(store.path()).unwrap(), b"[[[");
    let _ = std::fs::remove_dir_all(dir);
}

// ---- Routes ------------------------------------------------------------------------------

fn route_state(dir: &Path) -> AppState {
    AppState::new(Config {
        state_dir: Some(dir.to_string_lossy().into_owned()),
        ..crate::testutil::test_config()
    })
}

fn auth(token: &str) -> HeaderMap {
    let mut h = HeaderMap::new();
    h.insert(
        axum::http::header::AUTHORIZATION,
        format!("Bearer {token}").parse().unwrap(),
    );
    h
}

#[tokio::test]
async fn done_and_snooze_routes_act_and_refuse_without_auth() {
    let (dir, store) = scratch_store();
    let st = route_state(&dir);
    let id = add(&store, "start the pancakes", "2026-11-10T10:00", None);

    // Refused without the token, and with a wrong one; nothing changed.
    for headers in [HeaderMap::new(), auth("wrong")] {
        let done =
            jesse_reminder_done(State(st.clone()), UrlPath(id.clone()), headers.clone()).await;
        assert_eq!(done.unwrap_err().0, StatusCode::UNAUTHORIZED);
        let snooze = jesse_reminder_snooze(
            State(st.clone()),
            UrlPath(id.clone()),
            headers.clone(),
            None,
        )
        .await;
        assert_eq!(snooze.unwrap_err().0, StatusCode::UNAUTHORIZED);
        let list = jesse_reminders(State(st.clone()), headers).await;
        assert_eq!(list.unwrap_err().0, StatusCode::UNAUTHORIZED);
    }
    assert_eq!(
        store.load().unwrap().get(&id).unwrap().state,
        ReminderState::Active
    );

    // Snooze with no body is ten minutes. The store keeps whole seconds, so `before` is
    // truncated to one.
    let before = Utc::now() - chrono::Duration::seconds(1);
    let Json(v) = jesse_reminder_snooze(
        State(st.clone()),
        UrlPath(id.clone()),
        auth("test-token"),
        None,
    )
    .await
    .unwrap();
    assert_eq!(v["reminder"]["state"], "active");
    let r = store.load().unwrap().get(&id).unwrap().clone();
    let until = r.snooze_until.unwrap();
    assert!(until >= before + chrono::Duration::minutes(10));
    assert!(until <= Utc::now() + chrono::Duration::minutes(10));

    // With a body, its minutes.
    let Json(_) = jesse_reminder_snooze(
        State(st.clone()),
        UrlPath(id.clone()),
        auth("test-token"),
        Some(Json(SnoozeBody {
            minutes: Some(25),
            until: None,
        })),
    )
    .await
    .unwrap();
    let until = store
        .load()
        .unwrap()
        .get(&id)
        .unwrap()
        .snooze_until
        .unwrap();
    assert!(until >= before + chrono::Duration::minutes(25));

    // Out of range.
    let bad = jesse_reminder_snooze(
        State(st.clone()),
        UrlPath(id.clone()),
        auth("test-token"),
        Some(Json(SnoozeBody {
            minutes: Some(0),
            until: None,
        })),
    )
    .await;
    assert_eq!(bad.unwrap_err().0, StatusCode::BAD_REQUEST);

    // Done.
    let Json(v) = jesse_reminder_done(State(st.clone()), UrlPath(id.clone()), auth("test-token"))
        .await
        .unwrap();
    assert_eq!(v["reminder"]["state"], "done");
    let r = store.load().unwrap().get(&id).unwrap().clone();
    assert_eq!(r.state, ReminderState::Done);
    assert!(r.acked);
    assert_eq!(r.snooze_until, None);

    // Unknown ids are 404, for both verbs.
    let missing = jesse_reminder_done(
        State(st.clone()),
        UrlPath("rnope00".into()),
        auth("test-token"),
    )
    .await;
    assert_eq!(missing.unwrap_err().0, StatusCode::NOT_FOUND);
    let missing = jesse_reminder_snooze(
        State(st.clone()),
        UrlPath("rnope00".into()),
        auth("test-token"),
        None,
    )
    .await;
    assert_eq!(missing.unwrap_err().0, StatusCode::NOT_FOUND);

    // The list shows it.
    let Json(v) = jesse_reminders(State(st.clone()), auth("test-token"))
        .await
        .unwrap();
    assert_eq!(v["reminders"][0]["id"], id.as_str());
    let _ = std::fs::remove_dir_all(dir);
}

#[tokio::test]
async fn the_routes_are_mounted_behind_auth() {
    use tower::ServiceExt;
    let (dir, _store) = scratch_store();
    let app = crate::app(route_state(&dir));
    for (method, uri) in [
        ("GET", "/jesse/reminders"),
        ("POST", "/jesse/reminders/rabc123/done"),
        ("POST", "/jesse/reminders/rabc123/snooze"),
    ] {
        let req = axum::http::Request::builder()
            .method(method)
            .uri(uri)
            .body(axum::body::Body::empty())
            .unwrap();
        let res = app.clone().oneshot(req).await.unwrap();
        assert_eq!(res.status(), StatusCode::UNAUTHORIZED, "{method} {uri}");
    }
    let _ = std::fs::remove_dir_all(dir);
}

// ---- RM4: a fired reminder can be answered from the app ------------------------------------

/// A one-off that has FIRED (listed as `fired`, waiting for the owner) can be snoozed: it becomes
/// active with a pending snooze, the ticker fires it again when the snooze falls due, and Done
/// then finishes it. Then the same reminder, done, is no longer waiting for anyone.
#[tokio::test]
async fn a_fired_reminder_snoozes_fires_again_and_is_marked_done() {
    let (dir, store) = scratch_store();
    let st = route_state(&dir);
    let id = add(&store, "start the pancakes", "2026-11-10T10:00", None);
    let sink = FakeSink::default();
    tick_at(&store, utc(2026, 11, 10, 9, 0, 10), &sink).await;
    let r = store.load().unwrap().get(&id).unwrap().clone();
    assert_eq!(r.display_state(), "fired");
    assert!(r.needs_attention());
    assert_eq!(r.group(), "attention");

    // Snooze the fired one: active again, its next fire is the snooze, and it no longer
    // needs attention while the snooze is pending.
    let pressed = Utc::now();
    let Json(v) = jesse_reminder_snooze(
        State(st.clone()),
        UrlPath(id.clone()),
        auth("test-token"),
        Some(Json(SnoozeBody {
            minutes: Some(10),
            until: None,
        })),
    )
    .await
    .unwrap();
    assert_eq!(v["reminder"]["state"], "active");
    assert_eq!(v["reminder"]["needs_attention"], false);
    assert_eq!(v["reminder"]["group"], "upcoming");
    assert!(v["reminder"]["next_fire_utc"].is_string());
    let r = store.load().unwrap().get(&id).unwrap().clone();
    assert_eq!(r.state, ReminderState::Active);
    let until = r.snooze_until.expect("a pending snooze");
    assert!(until > pressed + chrono::Duration::minutes(9));
    assert_eq!(r.fire_at(), Some(until));

    // Nothing before the snooze falls due; at it, the same reminder fires again.
    tick_at(&store, until - chrono::Duration::seconds(30), &sink).await;
    assert_eq!(sink.sent.lock_ok().len(), 1);
    tick_at(&store, until + chrono::Duration::seconds(5), &sink).await;
    let sent = sink.sent.lock_ok().clone();
    assert_eq!(sent.len(), 2, "{sent:?}");
    assert_eq!(sent[1]["reminder_id"], id.as_str());
    let r = store.load().unwrap().get(&id).unwrap().clone();
    assert_eq!(r.fired_count, 2);
    assert_eq!(r.display_state(), "fired");
    assert!(r.needs_attention());

    // Done: finished and acknowledged, and nothing left to fire.
    let Json(v) = jesse_reminder_done(State(st.clone()), UrlPath(id.clone()), auth("test-token"))
        .await
        .unwrap();
    assert_eq!(v["reminder"]["state"], "done");
    assert_eq!(v["reminder"]["needs_attention"], false);
    assert_eq!(v["reminder"]["group"], "recent");
    let r = store.load().unwrap().get(&id).unwrap().clone();
    assert!(r.acked);
    assert_eq!(r.fire_at(), None);
    let _ = std::fs::remove_dir_all(dir);
}

/// `until` snoozes to an instant (the app's "tomorrow 09:00"), which may be more than the
/// 1440 minutes `minutes` allows; a past or far-off `until`, or one that does not parse, is a 400.
#[tokio::test]
async fn snooze_until_an_instant() {
    let (dir, store) = scratch_store();
    let st = route_state(&dir);
    let id = add(&store, "call the plumber", "2026-11-10T10:00", None);
    tick_at(&store, utc(2026, 11, 10, 9, 0, 10), &FakeSink::default()).await;

    let target = (Utc::now() + chrono::Duration::hours(30))
        .with_nanosecond(0)
        .unwrap();
    let body = |until: String| {
        Some(Json(SnoozeBody {
            minutes: Some(10),
            until: Some(until),
        }))
    };
    let Json(v) = jesse_reminder_snooze(
        State(st.clone()),
        UrlPath(id.clone()),
        auth("test-token"),
        body(target.to_rfc3339()),
    )
    .await
    .unwrap();
    assert_eq!(v["reminder"]["state"], "active");
    let r = store.load().unwrap().get(&id).unwrap().clone();
    assert_eq!(r.snooze_until, Some(target), "`until` wins over `minutes`");

    for bad in [
        (Utc::now() - chrono::Duration::minutes(1)).to_rfc3339(),
        (Utc::now() + chrono::Duration::days(8)).to_rfc3339(),
        "tomorrow".to_string(),
    ] {
        let res = jesse_reminder_snooze(
            State(st.clone()),
            UrlPath(id.clone()),
            auth("test-token"),
            body(bad.clone()),
        )
        .await;
        assert_eq!(res.unwrap_err().0, StatusCode::BAD_REQUEST, "{bad}");
    }
    assert_eq!(
        store.load().unwrap().get(&id).unwrap().snooze_until,
        Some(target),
        "a refused snooze changes nothing"
    );
    let _ = std::fs::remove_dir_all(dir);
}

/// The app's Cancel: the reminder stops, and is refused without the token.
#[tokio::test]
async fn cancel_route_cancels_and_refuses_without_auth() {
    let (dir, store) = scratch_store();
    let st = route_state(&dir);
    let id = add(
        &store,
        "water the plants",
        "08:00",
        Some(json!({"kind": "daily"})),
    );
    let refused =
        jesse_reminder_cancel(State(st.clone()), UrlPath(id.clone()), HeaderMap::new()).await;
    assert_eq!(refused.unwrap_err().0, StatusCode::UNAUTHORIZED);
    assert_eq!(
        store.load().unwrap().get(&id).unwrap().state,
        ReminderState::Active
    );
    let Json(v) = jesse_reminder_cancel(State(st.clone()), UrlPath(id.clone()), auth("test-token"))
        .await
        .unwrap();
    assert_eq!(v["reminder"]["state"], "cancelled");
    assert_eq!(v["reminder"]["group"], "recent");
    assert!(v["reminder"]["next_fire_utc"].is_null());
    let missing = jesse_reminder_cancel(
        State(st.clone()),
        UrlPath("rnope00".into()),
        auth("test-token"),
    )
    .await;
    assert_eq!(missing.unwrap_err().0, StatusCode::NOT_FOUND);
    let _ = std::fs::remove_dir_all(dir);
}

/// `GET /jesse/reminders` tells the app which reminders are waiting for the owner, which are
/// upcoming and which are recent, beside the fields it always had.
#[tokio::test]
async fn the_list_groups_fired_upcoming_and_recent() {
    let (dir, store) = scratch_store();
    let st = route_state(&dir);
    let sink = FakeSink::default();
    let fired = add(&store, "start the pancakes", "2026-11-10T10:00", None);
    let series_fired = add(
        &store,
        "take the pills",
        "09:30",
        Some(json!({"kind": "daily"})),
    );
    let series_done = add(
        &store,
        "stretch",
        "09:45",
        Some(json!({"kind": "weekdays"})),
    );
    let upcoming = add(&store, "dentist", "2026-11-20T15:00", None);
    let done = add(&store, "book the train", "2026-11-10T09:15", None);
    let cancelled = add(&store, "old idea", "2026-11-25T12:00", None);
    let snoozed = add(&store, "move the car", "2026-11-10T09:20", None);
    // 09:50 Rome: everything due by then has fired.
    tick_at(&store, utc(2026, 11, 10, 8, 50, 0), &sink).await;
    tick_at(&store, utc(2026, 11, 10, 9, 0, 10), &sink).await;
    for id in [&done, &series_done] {
        let _ = jesse_reminder_done(State(st.clone()), UrlPath(id.clone()), auth("test-token"))
            .await
            .unwrap();
    }
    let _ = jesse_reminder_cancel(
        State(st.clone()),
        UrlPath(cancelled.clone()),
        auth("test-token"),
    )
    .await
    .unwrap();
    let _ = jesse_reminder_snooze(
        State(st.clone()),
        UrlPath(snoozed.clone()),
        auth("test-token"),
        None,
    )
    .await
    .unwrap();

    let Json(v) = jesse_reminders(State(st.clone()), auth("test-token"))
        .await
        .unwrap();
    let by_id = |id: &str| {
        v["reminders"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["id"] == id)
            .unwrap()
            .clone()
    };
    let expect = [
        (&fired, "attention", "fired"),
        (&series_fired, "attention", "active"),
        (&series_done, "upcoming", "active"),
        (&upcoming, "upcoming", "active"),
        (&done, "recent", "done"),
        (&cancelled, "recent", "cancelled"),
        (&snoozed, "upcoming", "active"),
    ];
    for (id, group, state) in expect {
        let r = by_id(id);
        assert_eq!(r["group"], group, "{r}");
        assert_eq!(r["state"], state, "{r}");
        assert_eq!(r["needs_attention"], group == "attention", "{r}");
    }
    // When it fired, for the rows that did; when it closed, for the recent ones.
    assert!(by_id(&fired)["last_fired_at"].is_string());
    assert!(by_id(&fired)["last_fired_local"].is_string());
    assert!(by_id(&done)["closed_at"].is_string());
    assert!(by_id(&upcoming)["closed_at"].is_null());
    // The recurring one still says how it repeats and when it fires next.
    assert_eq!(by_id(&series_done)["recurrence"]["kind"], "weekdays");
    assert!(by_id(&series_done)["next_fire_utc"].is_string());
    let _ = std::fs::remove_dir_all(dir);
}

// ---- Notes on a reminder -------------------------------------------------------------------

/// The two note routes are mounted and refuse a request without the token.
#[tokio::test]
async fn the_note_routes_are_mounted_behind_auth() {
    use tower::ServiceExt;
    let (dir, store) = scratch_store();
    let id = add(&store, "start the pancakes", "2026-11-10T10:00", None);
    let app = crate::app(route_state(&dir));
    for (method, uri) in [
        ("POST", format!("/jesse/reminders/{id}/notes")),
        ("DELETE", format!("/jesse/reminders/{id}/notes/nabc123")),
    ] {
        for headers in [None, Some("Bearer wrong")] {
            let mut req = axum::http::Request::builder()
                .method(method)
                .uri(&uri)
                .header("content-type", "application/json");
            if let Some(h) = headers {
                req = req.header("authorization", h);
            }
            let res = app
                .clone()
                .oneshot(req.body(axum::body::Body::from(r#"{"text":"x"}"#)).unwrap())
                .await
                .unwrap();
            assert_eq!(res.status(), StatusCode::UNAUTHORIZED, "{method} {uri}");
        }
    }
    assert!(store.load().unwrap().get(&id).unwrap().notes.is_empty());
    let _ = std::fs::remove_dir_all(dir);
}

/// Through the mounted router: a note added to a fired, an upcoming and a repeating reminder,
/// listed with `note_count`, and deleted, with state, next fire and attention unchanged.
#[tokio::test]
async fn notes_are_added_listed_and_deleted_over_http_without_moving_the_reminder() {
    use tower::ServiceExt;
    let (dir, store) = scratch_store();
    let fired = add(&store, "call the plumber", "2026-11-10T10:00", None);
    let upcoming = add(&store, "dentist", "2026-11-12T07:30", None);
    let daily = add(
        &store,
        "take the pills",
        "07:30",
        Some(json!({"kind": "daily"})),
    );
    let sink = FakeSink::default();
    tick_at(&store, utc(2026, 11, 10, 9, 0, 10), &sink).await;
    let app = crate::app(route_state(&dir));
    let call = |method: &'static str, uri: String, body: Option<&'static str>| {
        let app = app.clone();
        async move {
            let req = axum::http::Request::builder()
                .method(method)
                .uri(uri)
                .header("authorization", "Bearer test-token")
                .header("content-type", "application/json")
                .body(
                    body.map(axum::body::Body::from)
                        .unwrap_or_else(axum::body::Body::empty),
                )
                .unwrap();
            let res = app.oneshot(req).await.unwrap();
            let status = res.status();
            let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
                .await
                .unwrap();
            (
                status,
                serde_json::from_slice::<Value>(&bytes).unwrap_or(Value::Null),
            )
        }
    };
    let shape = |r: &crate::reminders::Reminder| {
        (r.state, r.fire_at(), r.needs_attention(), r.snooze_until)
    };
    for id in [&fired, &upcoming, &daily] {
        let before = shape(store.load().unwrap().get(id).unwrap());
        let (status, v) = call(
            "POST",
            format!("/jesse/reminders/{id}/notes"),
            Some(r#"{"text":"ring before noon"}"#),
        )
        .await;
        assert_eq!(status, StatusCode::OK, "{id}");
        assert_eq!(v["note"]["author"], "user");
        assert_eq!(v["reminder"]["note_count"], 1);
        let note_id = v["note"]["id"].as_str().unwrap().to_string();
        assert_eq!(
            shape(store.load().unwrap().get(id).unwrap()),
            before,
            "{id}: add moved it"
        );

        let (_, list) = call("GET", "/jesse/reminders".into(), None).await;
        let row = list["reminders"]
            .as_array()
            .unwrap()
            .iter()
            .find(|r| r["id"] == id.as_str())
            .unwrap()
            .clone();
        assert_eq!(row["note_count"], 1);
        assert_eq!(row["notes"][0]["text"], "ring before noon");

        let (status, v) = call(
            "DELETE",
            format!("/jesse/reminders/{id}/notes/{note_id}"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(v["reminder"]["note_count"], 0);
        assert_eq!(
            shape(store.load().unwrap().get(id).unwrap()),
            before,
            "{id}: delete moved it"
        );
        let (status, _) = call(
            "DELETE",
            format!("/jesse/reminders/{id}/notes/{note_id}"),
            None,
        )
        .await;
        assert_eq!(status, StatusCode::NOT_FOUND);
    }
    assert!(store.load().unwrap().get(&fired).unwrap().needs_attention());
    let (status, _) = call(
        "POST",
        "/jesse/reminders/rnope00/notes".into(),
        Some(r#"{"text":"x"}"#),
    )
    .await;
    assert_eq!(status, StatusCode::NOT_FOUND);
    let (status, _) = call(
        "POST",
        format!("/jesse/reminders/{fired}/notes"),
        Some(r#"{"text":"  "}"#),
    )
    .await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let _ = std::fs::remove_dir_all(dir);
}

/// One press of Add is one note, however many times it reaches the bridge: a second POST with
/// the same `client_key` (a retry after the first answer was lost, or a replay from the
/// app's offline queue) answers the note the first one wrote and adds nothing.
#[tokio::test]
async fn a_note_sent_again_with_its_key_is_kept_once() {
    use tower::ServiceExt;
    let (dir, store) = scratch_store();
    let id = add(&store, "call the plumber", "2026-11-10T10:00", None);
    let app = crate::app(route_state(&dir));
    let post = |body: &'static str| {
        let app = app.clone();
        let uri = format!("/jesse/reminders/{id}/notes");
        async move {
            let req = axum::http::Request::builder()
                .method("POST")
                .uri(uri)
                .header("authorization", "Bearer test-token")
                .header("content-type", "application/json")
                .body(axum::body::Body::from(body))
                .unwrap();
            let res = app.oneshot(req).await.unwrap();
            let status = res.status();
            let bytes = axum::body::to_bytes(res.into_body(), 1 << 20)
                .await
                .unwrap();
            (
                status,
                serde_json::from_slice::<Value>(&bytes).unwrap_or(Value::Null),
            )
        }
    };
    let body = r#"{"text":"ask about the pressure","client_key":"note-key-1"}"#;
    let (first_status, first) = post(body).await;
    let (second_status, second) = post(body).await;
    assert_eq!(first_status, StatusCode::OK);
    assert_eq!(second_status, StatusCode::OK);
    assert_eq!(first["note"]["id"], second["note"]["id"]);
    assert_eq!(second["reminder"]["note_count"], 1);
    let notes = store.load().unwrap().get(&id).unwrap().notes.clone();
    assert_eq!(notes.len(), 1, "{notes:?}");
    assert_eq!(notes[0].client_key.as_deref(), Some("note-key-1"));
    // The same words under another key are another note.
    let (status, _) = post(r#"{"text":"ask about the pressure","client_key":"another-key"}"#).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(store.load().unwrap().get(&id).unwrap().notes.len(), 2);
    // A key that is not letters, digits and `-` is refused.
    let (status, _) = post(r#"{"text":"x","client_key":"no spaces please"}"#).await;
    assert_eq!(status, StatusCode::BAD_REQUEST);
    let _ = std::fs::remove_dir_all(dir);
}

/// The note route reads a small body, and a larger one is refused by its size rather than
/// buffered as an attachment-sized body: with no token at all, a body past the limit is
/// `413`, and a small one is `401`.
#[tokio::test]
async fn a_reminder_route_refuses_a_large_body_by_its_size() {
    use tower::ServiceExt;
    let (dir, store) = scratch_store();
    let id = add(&store, "call the plumber", "2026-11-10T10:00", None);
    let app = crate::app(route_state(&dir));
    let big = format!(
        r#"{{"text":"{}"}}"#,
        "x".repeat(crate::remindersvc::REMINDER_BODY_LIMIT + 1)
    );
    for path in ["notes"] {
        let send = |body: String| {
            let app = app.clone();
            let uri = format!("/jesse/reminders/{id}/{path}");
            async move {
                let req = axum::http::Request::builder()
                    .method("POST")
                    .uri(uri)
                    .header("content-type", "application/json")
                    .header("content-length", body.len().to_string())
                    .body(axum::body::Body::from(body))
                    .unwrap();
                app.oneshot(req).await.unwrap().status()
            }
        };
        assert_eq!(
            send(big.clone()).await,
            StatusCode::PAYLOAD_TOO_LARGE,
            "{path}"
        );
        assert_eq!(
            send(r#"{"text":"x"}"#.to_string()).await,
            StatusCode::UNAUTHORIZED,
            "{path}"
        );
    }
    assert!(store.load().unwrap().get(&id).unwrap().notes.is_empty());
    let _ = std::fs::remove_dir_all(dir);
}
