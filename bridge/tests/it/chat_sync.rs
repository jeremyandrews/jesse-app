//! What a client that is already up to date downloads: only the conversations that changed
//! (`changes_since`), and the newest page of a transcript before the rest (`last`, `before`).

use crate::common::*;
use crate::integration::{conv_fixture, own_transcript, set_mtime_secs, write_transcript};
use axum::body::Body;
use axum::http::{Request, StatusCode};
use jesse_bridge::*;
use serde_json::{json, Value};
use std::collections::{BTreeMap, BTreeSet};
use std::path::PathBuf;
use std::time::Instant;
use tower::ServiceExt;

struct Fixture {
    cfg: Config,
    st: AppState,
    proj: PathBuf,
    state_dir: PathBuf,
    roots: Vec<PathBuf>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        for root in &self.roots {
            let _ = std::fs::remove_dir_all(root);
        }
    }
}

/// `n` conversations with one transcript each, `chat-0` the oldest, on a bridge that keeps its
/// state on disk.
fn chats(n: u64) -> Fixture {
    let (home, vault, proj) = conv_fixture();
    let state_dir = std::env::temp_dir().join(format!("jesse-state-{}", random_hex()));
    let cfg = Config {
        home: home.to_string_lossy().into_owned(),
        vault: vault.clone(),
        state_dir: Some(state_dir.to_string_lossy().into_owned()),
        rate_per_min: 100_000,
        ..test_config()
    };
    let st = AppState::new(cfg.clone());
    for i in 0..n {
        let stem = format!("chat-{i}");
        write_transcript(&proj, &stem, &format!("question number {i}"));
        set_mtime_secs(&proj.join(format!("{stem}.jsonl")), 1_000 + i);
        own_transcript(&st, &stem);
    }
    Fixture {
        cfg,
        st,
        proj,
        roots: vec![home, PathBuf::from(vault), state_dir.clone()],
        state_dir,
    }
}

impl Fixture {
    /// The bridge again, from what is on disk.
    fn restart(&mut self) {
        self.st = AppState::new(self.cfg.clone());
    }

    async fn raw(&self, uri: &str, gzip: bool) -> (StatusCode, Vec<u8>) {
        let mut b = Request::builder()
            .uri(uri)
            .header("authorization", "Bearer test-token");
        if gzip {
            b = b.header("accept-encoding", "gzip");
        }
        let resp = app(self.st.clone())
            .oneshot(b.body(Body::empty()).unwrap())
            .await
            .unwrap();
        let status = resp.status();
        let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
            .await
            .unwrap();
        (status, bytes.to_vec())
    }

    async fn get(&self, uri: &str) -> Value {
        let (status, body) = self.raw(uri, false).await;
        assert_eq!(
            status,
            StatusCode::OK,
            "{uri}: {}",
            String::from_utf8_lossy(&body)
        );
        serde_json::from_slice(&body).unwrap()
    }

    async fn list(&self, query: &str) -> Value {
        self.get(&format!("/jesse/conversations?{query}")).await
    }

    /// A full answer, and the token it ends on.
    async fn full(&self) -> (Value, String) {
        let body = self.list("changes_since=").await;
        assert_eq!(body["full"], true);
        let token = token(&body);
        (body, token)
    }

    async fn since(&self, token: &str) -> Value {
        self.list(&format!("changes_since={token}")).await
    }

    async fn delete(&self, cid: &str) {
        let req = conversation_delete_request(Some("Bearer test-token"), cid);
        let resp = app(self.st.clone()).oneshot(req).await.unwrap();
        assert_eq!(resp.status(), StatusCode::NO_CONTENT);
    }
}

fn cid(i: u64) -> String {
    orphan_conversation_id(&format!("chat-{i}"))
}

fn token(body: &Value) -> String {
    body["sync_token"].as_str().expect("a token").to_string()
}

/// What a token covers, without the hour it was given out in, which may pass during a test.
fn covers(token: &str) -> &str {
    token.rsplit_once('.').expect("a token of parts").0
}

fn ids(body: &Value) -> Vec<String> {
    body["conversations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["conversation_id"].as_str().unwrap().to_string())
        .collect()
}

/// A client that applies rows as they come, so what it ends up holding can be compared with
/// what the bridge has.
#[derive(Default)]
struct Client {
    rows: BTreeMap<String, Value>,
}

impl Client {
    fn apply(&mut self, body: &Value) {
        for row in body["conversations"].as_array().unwrap() {
            let id = row["conversation_id"].as_str().unwrap().to_string();
            self.rows.insert(id, row.clone());
        }
        for gone in body["deleted"].as_array().unwrap() {
            self.rows.remove(gone["conversation_id"].as_str().unwrap());
        }
    }

    fn assert_matches(&self, full: &Value) {
        let mut all = Client::default();
        all.apply(full);
        assert_eq!(self.rows, all.rows);
    }
}

// ---- The list --------------------------------------------------------------------------------

#[tokio::test]
async fn each_kind_of_change_is_in_the_next_answer_and_nothing_else_is() {
    let f = chats(6);
    let (_, mut at) = f.full().await;
    let flags = |json: Value| serde_json::from_value::<FlagUpdate>(json).unwrap();
    type Change<'a> = Box<dyn Fn() + 'a>;
    let changes: Vec<(&str, Change)> = vec![
        (
            "reply",
            Box::new(|| {
                f.st.conversations.note_reply(&cid(0), 9_000);
            }),
        ),
        ("title", Box::new(|| f.st.titles.set(&cid(1), "A new name"))),
        (
            "favorite",
            Box::new(|| {
                f.st.flags.apply(
                    &cid(2),
                    &flags(json!({"favorite": true, "favorite_updated_ms": 5})),
                );
            }),
        ),
        (
            "archive",
            Box::new(|| {
                f.st.flags.apply(
                    &cid(3),
                    &flags(json!({"archived": true, "archived_updated_ms": 5})),
                );
            }),
        ),
        (
            "read state",
            Box::new(|| {
                f.st.flags.apply(
                    &cid(4),
                    &flags(json!({"read_through_ms": 9, "read_updated_ms": 5})),
                );
            }),
        ),
        (
            "the transcript's time",
            Box::new(|| set_mtime_secs(&f.proj.join("chat-5.jsonl"), 2_000)),
        ),
    ];
    for (i, (what, change)) in changes.iter().enumerate() {
        change();
        let body = f.since(&at).await;
        assert_eq!(ids(&body), [cid(i as u64)], "{what}");
        assert_eq!(body["full"], false, "{what}");
        let (full, _) = f.full().await;
        let row = &body["conversations"][0];
        assert!(
            full["conversations"].as_array().unwrap().contains(row),
            "{what}: the row is the one the whole list has"
        );
        at = token(&body);
    }
}

#[tokio::test]
async fn a_new_conversation_is_a_change() {
    let f = chats(3);
    let (_, at) = f.full().await;
    f.st.conversations
        .register(&orphan_conversation_id("new"), None, 5_000);
    assert_eq!(
        ids(&f.since(&at).await),
        [orphan_conversation_id("new")],
        "it has no transcript yet"
    );
}

#[tokio::test]
async fn nothing_changed_is_no_rows_and_the_same_token() {
    let f = chats(40);
    let (_, at) = f.full().await;
    let body = f.since(&at).await;
    assert_eq!(covers(&token(&body)), covers(&at));
    assert_eq!(
        body,
        json!({"conversations": [], "deleted": [], "full": false, "sync_token": token(&body)})
    );
}

/// Whether a deletion happened before or after the token, the client is told of it.
#[tokio::test]
async fn every_answer_has_every_tombstone() {
    let f = chats(5);
    f.delete(&cid(0)).await;
    let (_, at) = f.full().await;
    f.delete(&cid(1)).await;
    let body = f.since(&at).await;
    assert!(ids(&body).is_empty(), "a deleted conversation has no row");
    let gone: BTreeSet<&str> = body["deleted"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["conversation_id"].as_str().unwrap())
        .collect();
    assert_eq!(gone, BTreeSet::from([cid(0).as_str(), cid(1).as_str()]));
}

#[tokio::test]
async fn a_restart_keeps_the_token_and_sees_what_changed_meanwhile() {
    let mut f = chats(20);
    let (_, at) = f.full().await;
    f.restart();
    let body = f.since(&at).await;
    assert_eq!(body["full"], false);
    assert!(ids(&body).is_empty(), "a deploy is not a change");

    f.st.titles.set(&cid(3), "Named before the restart");
    f.restart();
    f.st.titles.set(&cid(4), "Named after it");
    let changed: BTreeSet<String> = ids(&f.since(&at).await).into_iter().collect();
    assert_eq!(changed, BTreeSet::from([cid(3), cid(4)]));
}

#[tokio::test]
async fn a_token_that_cannot_be_trusted_gets_the_whole_list() {
    let mut f = chats(4);
    let (_, at) = f.full().await;
    let parts: Vec<&str> = at.split('.').collect();
    let [record, number, hour] = parts[..] else {
        panic!("a token of three parts: {at}")
    };
    let long_ago = hour.parse::<u64>().unwrap() - 24 * 365 * 10;
    let ahead = number.parse::<u64>().unwrap() + 1;
    let tomorrow = hour.parse::<u64>().unwrap() + 24;
    for (why, bad) in [
        ("not a token", "nonsense".to_string()),
        ("half a token", format!("{record}.{number}")),
        ("too long", format!("{at}.1")),
        ("not a number", format!("{record}.x.{hour}")),
        ("another record's", format!("ffffffff.{number}.{hour}")),
        ("never given out", format!("{record}.{ahead}.{hour}")),
        ("too old", format!("{record}.{number}.{long_ago}")),
        ("from the future", format!("{record}.{number}.{tomorrow}")),
    ] {
        let body = f.since(&bad).await;
        assert_eq!(body["full"], true, "{why}");
        assert_eq!(ids(&body).len(), 4, "{why}");
        assert_eq!(
            covers(&token(&body)),
            covers(&at),
            "{why}: and a token to go on with"
        );
    }

    // The record is lost, then damaged.
    let record_file = f.state_dir.join("list-changes.json");
    std::fs::remove_file(&record_file).expect("the record is in the state directory");
    f.restart();
    let body = f.since(&at).await;
    assert_eq!(body["full"], true, "lost");
    let at = token(&body);
    assert_eq!(f.since(&at).await["full"], false);
    let text = std::fs::read_to_string(&record_file).unwrap();
    std::fs::write(&record_file, &text[..text.len() / 2]).unwrap();
    f.restart();
    assert_eq!(f.since(&at).await["full"], true, "damaged");
}

/// A record put back from a backup knows nothing of the numbers given out since. A change made
/// after it was put back must still reach a client holding one of those.
#[tokio::test]
async fn an_older_copy_of_the_record_hides_no_change() {
    let mut f = chats(4);
    f.full().await;
    let record_file = f.state_dir.join("list-changes.json");
    let backup = std::fs::read(&record_file).unwrap();
    for i in 0..3 {
        f.st.titles.set(&cid(i), "Renamed");
    }
    let (full, at) = f.full().await;
    let mut client = Client::default();
    client.apply(&full);

    std::fs::write(&record_file, backup).unwrap();
    f.restart();
    for name in ["One", "Two", "Three", "Four", "Five"] {
        f.st.titles.set(&cid(3), name);
        f.full().await;
    }
    client.apply(&f.since(&at).await);
    client.assert_matches(&f.full().await.0);
}

/// The same, with a row that is back at what the copy says. Nothing about that row looks changed,
/// but a client that followed the lost numbers holds something else.
#[tokio::test]
async fn an_older_copy_of_the_record_hides_no_row_that_went_back() {
    let mut f = chats(4);
    f.st.titles.set(&cid(0), "First name");
    f.full().await;
    let record_file = f.state_dir.join("list-changes.json");
    let backup = std::fs::read(&record_file).unwrap();
    f.st.titles.set(&cid(0), "Second name");
    let (full, at) = f.full().await;
    let mut client = Client::default();
    client.apply(&full);

    std::fs::write(&record_file, backup).unwrap();
    f.restart();
    f.st.titles.set(&cid(0), "First name");
    f.st.titles
        .set(&cid(3), "Another chat moves the numbers on");
    f.full().await;
    let body = f.since(&at).await;
    assert_eq!(
        body["full"], true,
        "the token is from numbers this record never gave out"
    );
    client.apply(&body);
    client.assert_matches(&f.full().await.0);
}

/// Numbers follow the clock, so there are gaps between them, and no token stands for one.
#[tokio::test]
async fn a_number_between_two_that_were_given_out_gets_the_whole_list() {
    let f = chats(4);
    let (_, early) = f.full().await;
    let number = |token: &str| -> u64 { token.split('.').nth(1).unwrap().parse().unwrap() };
    // Until the clock has passed the last number, the next one follows it without a gap.
    let clock = || {
        std::time::SystemTime::now()
            .duration_since(std::time::UNIX_EPOCH)
            .unwrap()
            .as_millis() as u64
    };
    while clock() <= number(&early) + 5 {
        tokio::time::sleep(std::time::Duration::from_millis(1)).await;
    }
    f.st.titles.set(&cid(1), "Renamed");
    let (_, late) = f.full().await;
    assert!(number(&late) > number(&early) + 1);
    let parts: Vec<&str> = early.split('.').collect();
    let between = format!("{}.{}.{}", parts[0], number(&early) + 1, parts[2]);
    let body = f.since(&between).await;
    assert_eq!(body["full"], true);
    assert_eq!(ids(&body).len(), 4);
    assert_eq!(
        ids(&f.since(&early).await),
        [cid(1)],
        "the real one still works"
    );
}

/// The client keeps the token of its first page, so a change made while it reads the rest is
/// sent again rather than lost.
#[tokio::test]
async fn a_change_between_two_pages_is_not_lost() {
    let f = chats(10);
    let mut client = Client::default();
    let first = f.list("changes_since=&limit=4&offset=0").await;
    assert_eq!(first["full"], true);
    assert_eq!(first["total"], 10);
    assert_eq!(first["has_more"], true);
    client.apply(&first);
    // One already read, and one still to come.
    f.st.titles.set(&cid(9), "Renamed behind the reader");
    f.st.titles.set(&cid(0), "Renamed ahead of the reader");
    for offset in [4, 8] {
        client.apply(&f.list(&format!("limit=4&offset={offset}")).await);
    }
    client.apply(&f.since(&token(&first)).await);
    client.assert_matches(&f.full().await.0);
}

/// Many changes come a page at a time, and each page's token is a place to go on from.
#[tokio::test]
async fn changes_can_be_paged_and_each_page_can_be_the_last_one_seen() {
    let f = chats(12);
    let (full, start) = f.full().await;
    let mut client = Client::default();
    client.apply(&full);
    for i in 0..7 {
        f.st.titles.set(&cid(i), "Renamed");
    }
    let mut at = start.clone();
    let mut pages = Vec::new();
    loop {
        let body = f.list(&format!("changes_since={at}&limit=3")).await;
        assert_eq!(body["full"], false);
        client.apply(&body);
        pages.push(ids(&body).len());
        at = token(&body);
        if pages.len() == 1 {
            // Changed after its page was read: it comes again.
            let again = ids(&body)[0].clone();
            f.st.titles.set(&again, "Renamed twice");
        }
        if body["has_more"] == false {
            break;
        }
    }
    assert_eq!(pages, [3, 3, 2]);
    client.assert_matches(&f.full().await.0);
    assert!(ids(&f.since(&at).await).is_empty());
}

/// Requests at once, with changes landing all the while. Whatever the interleaving, a client
/// that follows its own tokens ends with what the bridge has.
#[tokio::test(flavor = "multi_thread", worker_threads = 4)]
async fn requests_at_once_never_skip_a_change() {
    let f = std::sync::Arc::new(chats(30));
    let writing = std::sync::Arc::new(std::sync::atomic::AtomicBool::new(true));
    let mut clients = Vec::new();
    for _ in 0..4 {
        let (f, writing) = (f.clone(), writing.clone());
        clients.push(tokio::spawn(async move {
            let (full, mut at) = f.full().await;
            let mut client = Client::default();
            client.apply(&full);
            loop {
                let last = !writing.load(std::sync::atomic::Ordering::SeqCst);
                let body = f.since(&at).await;
                assert_eq!(body["full"], false);
                client.apply(&body);
                at = token(&body);
                if last {
                    return client;
                }
            }
        }));
    }
    for round in 0..40u64 {
        f.st.titles.set(&cid(round % 30), &format!("Name {round}"));
        f.st.conversations
            .register(&orphan_conversation_id(&format!("new-{round}")), None, 7);
        tokio::task::yield_now().await;
    }
    writing.store(false, std::sync::atomic::Ordering::SeqCst);
    let mut held = Vec::new();
    for client in clients {
        held.push(client.await.unwrap());
    }
    let (full, _) = f.full().await;
    for client in held {
        client.assert_matches(&full);
    }
}

#[tokio::test]
async fn since_and_changes_since_do_not_mix() {
    let f = chats(2);
    let (status, _) = f
        .raw("/jesse/conversations?since=5&changes_since=", false)
        .await;
    assert_eq!(
        status,
        StatusCode::BAD_REQUEST,
        "the token would stand for rows that were left out"
    );
}

/// A client that asks for none of it gets the keys it always got, and leaves no record behind.
#[tokio::test]
async fn a_plain_list_has_no_new_keys() {
    let f = chats(3);
    let keys =
        |body: &Value| -> Vec<String> { body.as_object().unwrap().keys().cloned().collect() };
    assert_eq!(keys(&f.list("").await), ["conversations", "deleted"]);
    assert_eq!(
        keys(&f.list("limit=2").await),
        ["conversations", "deleted", "has_more", "total"]
    );
    assert!(!f.state_dir.join("list-changes.json").exists());
}

// ---- The transcript --------------------------------------------------------------------------

const CHAT: &str = "0f8c2b1e-1111-4222-8333-444444444444";

/// One conversation over `segments`: each is its number of exchanges, or `None` for a segment
/// whose file is gone.
fn long_chat(f: &Fixture, segments: &[Option<usize>]) {
    f.st.conversations.register(CHAT, None, 1);
    let mut n = 0;
    for (s, exchanges) in segments.iter().enumerate() {
        let sid = format!("segment-{s}");
        f.st.conversations.bind_session(CHAT, &sid);
        let Some(exchanges) = exchanges else { continue };
        let mut text = String::new();
        for _ in 0..*exchanges {
            text.push_str(&exchange(n));
            n += 1;
        }
        std::fs::write(f.proj.join(format!("{sid}.jsonl")), text).unwrap();
    }
}

fn exchange(n: usize) -> String {
    // A tool call between them, so turns and lines do not count alike.
    format!(
        "{}\n{}\n{}\n",
        json!({"type": "user", "timestamp": format!("2026-01-01T00:{:02}:{:02}Z", n / 60, n % 60),
               "message": {"content": format!("question {n}")}}),
        json!({"type": "assistant",
               "message": {"content": [{"type": "tool_use", "id": format!("t{n}"), "name": "Read"}]}}),
        json!({"type": "assistant",
               "message": {"content": [{"type": "text", "text": format!("answer {n}")}]}}),
    )
}

impl Fixture {
    async fn turns(&self, query: &str) -> Value {
        self.get(&format!("/jesse/conversations/{CHAT}/transcript?{query}"))
            .await
    }

    /// Every page from the end, joined, with how many turns each held.
    async fn joined(&self, n: usize) -> (Vec<Value>, Vec<usize>) {
        let mut page = self.turns(&format!("last={n}")).await;
        let (mut all, mut sizes) = (Vec::new(), Vec::new());
        loop {
            let turns = page["turns"].as_array().unwrap().clone();
            sizes.push(turns.len());
            all.splice(0..0, turns);
            if page["has_older"] == false {
                assert!(page["before"].is_null(), "nothing above, so no cursor");
                return (all, sizes);
            }
            let before = page["before"].as_str().expect("a cursor").to_string();
            page = self.turns(&format!("before={before}&last={n}")).await;
        }
    }
}

#[tokio::test]
async fn joined_history_pages_are_the_full_read() {
    for segments in [
        &[Some(25)][..],
        &[Some(7), Some(11), Some(4)],
        &[Some(7), None, Some(11)],
        &[None, Some(9)],
        &[Some(9), None],
    ] {
        let f = chats(0);
        long_chat(&f, segments);
        let full = f.turns("").await;
        let all = full["turns"].as_array().unwrap();
        for n in [1, 6, 1_000] {
            let (joined, sizes) = f.joined(n).await;
            assert_eq!(&joined, all, "{segments:?} by {n}");
            assert!(sizes[..sizes.len() - 1].iter().all(|s| *s == n));
        }
        let newest = f.turns("last=6").await;
        assert_eq!(newest["turns"].as_array().unwrap(), &all[all.len() - 6..]);
        assert_eq!(newest["next_cursor"], full["next_cursor"], "{segments:?}");
    }
}

#[tokio::test]
async fn after_goes_on_from_a_newest_page() {
    let f = chats(0);
    long_chat(&f, &[Some(3), Some(40)]);
    let newest = f.turns("last=5").await;
    let at = newest["next_cursor"].as_str().unwrap().to_string();
    assert_eq!(f.turns(&format!("after={at}")).await["turns"], json!([]));

    let file = f.proj.join("segment-1.jsonl");
    let mut text = std::fs::read_to_string(&file).unwrap();
    text.push_str(&exchange(43));
    std::fs::write(&file, &text).unwrap();
    // The page above is where it was, though the end has moved.
    let before = newest["before"].as_str().unwrap();
    let above = f.turns(&format!("before={before}&last=5")).await;
    let full = f.turns("").await;
    let all = full["turns"].as_array().unwrap();
    assert_eq!(above["turns"].as_array().unwrap(), &all[86 - 10..86 - 5]);

    let delta = f.turns(&format!("after={at}")).await;
    assert_eq!(delta["turns"].as_array().unwrap(), &all[86..]);
    assert_eq!(delta["next_cursor"], full["next_cursor"]);
}

/// The file a cursor points into was swept away meanwhile: what is above it is still served.
#[tokio::test]
async fn a_cursor_into_a_file_that_is_gone_goes_on_above_it() {
    let f = chats(0);
    long_chat(&f, &[Some(4), Some(4), Some(4)]);
    let page = f.turns("last=12").await;
    let before = page["before"].as_str().unwrap();
    assert!(before.starts_with("segment-1:"), "{before}");
    std::fs::remove_file(f.proj.join("segment-1.jsonl")).unwrap();
    let above = f.turns(&format!("before={before}&last=3")).await;
    let texts: Vec<&str> = above["turns"]
        .as_array()
        .unwrap()
        .iter()
        .map(|t| t["text"].as_str().unwrap())
        .collect();
    assert_eq!(texts, ["answer 2", "question 3", "answer 3"]);
    assert_eq!(above["has_older"], true);
}

/// Two replies with the same words, and the file belongs to the first. A page holding only the
/// second must not show it there.
#[tokio::test]
async fn a_returned_file_stays_with_its_own_turn() {
    let script = crate::integration::artifact_script(&[("data.csv", "a,b\\n")]);
    let mut f = chats(0);
    f.cfg.claude_bin = write_fake_claude(&script).to_string_lossy().into_owned();
    f.restart();
    let ask = json!({"mode": "tell", "text": "make me a file", "conversation_id": CHAT});
    let resp = app(f.st.clone())
        .oneshot(jesse_request(Some("Bearer test-token"), &ask.to_string()))
        .await
        .unwrap();
    let job: Value = serde_json::from_str(&body_string(resp).await).unwrap();
    let job = job["job_id"].as_str().unwrap();
    crate::integration::wait_for_status(&f.st, job, "done").await;
    f.st.conversations.bind_session(CHAT, "segment-0");
    let say = |text: &str| {
        let content = json!({"content": [{"type": "text", "text": text}]});
        format!("{}\n", json!({"type": "assistant", "message": content}))
    };
    std::fs::write(
        f.proj.join("segment-0.jsonl"),
        [
            say("here they are"),
            say("in between"),
            say("here they are"),
        ]
        .concat(),
    )
    .unwrap();

    let full = f.turns("").await;
    assert_eq!(full["turns"][0]["artifacts"][0]["filename"], "data.csv");
    let (joined, _) = f.joined(1).await;
    assert_eq!(&joined, full["turns"].as_array().unwrap());
}

/// A harness that keeps its threads itself, so there is no file to read a history from. Counts
/// how often it is asked for one.
#[derive(Default)]
struct StoredHistory(std::sync::Arc<std::sync::atomic::AtomicUsize>);

impl Harness for StoredHistory {
    fn id(&self) -> &'static str {
        "test-stored-history"
    }
    fn streams_text(&self) -> bool {
        false
    }
    fn shipped_rows(&self) -> &'static [ContainmentRow] {
        &CODEX_SHIPPED_ROWS
    }
    fn expresses(&self, _capability: Capability) -> bool {
        true
    }
    fn capability_args(&self, _cfg: &Config, _capability: Capability, _mcp: McpSet) -> Vec<String> {
        Vec::new()
    }
    fn transcript_dir(&self, _cfg: &Config) -> Option<PathBuf> {
        None
    }
    fn supports_wire(&self, wire: Wire) -> bool {
        matches!(wire, Wire::Messages)
    }
    fn attachment_support(&self) -> &'static AttachmentSupport {
        &CLAUDE_CODE_ATTACHMENTS
    }
    /// Nine turns, with a gap in the numbering where a message had nothing to show.
    fn hydrate(&self, _cfg: &Config, session_id: &str) -> Option<Vec<HydratedTurn>> {
        self.0.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        let turn = |i: usize| HydratedTurn {
            role: ["user", "assistant"][i % 2].to_string(),
            text: format!("stored {i}"),
            timestamp: None,
            turn_key: Some(format!("{session_id}:{i}")),
            artifacts: Vec::new(),
            narration: false,
        };
        let shown = (0..10).filter(|i| *i != 4).map(turn).collect();
        (session_id == "stored-1").then_some(shown)
    }
    fn runner(&self) -> Runner<'_> {
        unreachable!("no turn runs here")
    }
}

#[tokio::test]
async fn a_history_with_no_file_is_paged_too() {
    let mut f = chats(0);
    f.cfg.harnesses = std::sync::Arc::new(HarnessRegistry::new(vec![Box::new(
        StoredHistory::default(),
    )]));
    f.restart();
    long_chat(&f, &[Some(3)]);
    f.st.conversations.bind_session(CHAT, "stored-1");
    f.st.conversations.bind_session(CHAT, "segment-2");
    std::fs::write(f.proj.join("segment-2.jsonl"), exchange(3)).unwrap();
    let full = f.turns("").await;
    assert_eq!(full["turns"].as_array().unwrap().len(), 6 + 9 + 2);
    for n in [1, 4, 7] {
        let (joined, _) = f.joined(n).await;
        assert_eq!(&joined, full["turns"].as_array().unwrap(), "by {n}");
    }
    assert_eq!(f.turns("last=4").await["next_cursor"], full["next_cursor"]);
}

#[tokio::test]
async fn a_bad_page_request_is_refused() {
    let f = chats(0);
    long_chat(&f, &[Some(4)]);
    for query in [
        "last=0",
        "last=x",
        "before=segment-0:5",
        "before=nonsense&last=2",
        "before=elsewhere:5&last=2",
        "before=segment-0:x&last=2",
        "after=0:0&last=2",
    ] {
        let uri = format!("/jesse/conversations/{CHAT}/transcript?{query}");
        assert_eq!(
            f.raw(&uri, false).await.0,
            StatusCode::BAD_REQUEST,
            "{query}"
        );
    }
}

/// The whole history is read for a page, so a cursor that cannot be one is refused before that.
#[tokio::test]
async fn a_bad_cursor_is_refused_before_the_history_is_read() {
    let reads = std::sync::Arc::new(std::sync::atomic::AtomicUsize::new(0));
    let mut f = chats(0);
    f.cfg.harnesses = std::sync::Arc::new(HarnessRegistry::new(vec![Box::new(StoredHistory(
        reads.clone(),
    ))]));
    f.restart();
    f.st.conversations.register(CHAT, None, 1);
    f.st.conversations.bind_session(CHAT, "stored-1");
    let read = || reads.load(std::sync::atomic::Ordering::SeqCst);
    for before in ["nonsense", "elsewhere:5", "stored-1:x"] {
        let uri = format!("/jesse/conversations/{CHAT}/transcript?last=1&before={before}");
        assert_eq!(f.raw(&uri, false).await.0, StatusCode::BAD_REQUEST);
        assert_eq!(read(), 0, "{before}");
    }
    f.turns("last=1&before=stored-1:5").await;
    assert_eq!(read(), 1);
}

#[tokio::test]
async fn an_empty_history_is_an_empty_page() {
    let f = chats(0);
    long_chat(&f, &[None]);
    assert_eq!(
        f.turns("last=30").await,
        json!({"conversation_id": CHAT, "turns": [], "next_cursor": "0:0",
               "before": null, "has_older": false})
    );
    let plain = f.turns("").await;
    let keys: Vec<&String> = plain.as_object().unwrap().keys().collect();
    assert_eq!(keys, ["conversation_id", "next_cursor", "turns"]);
}

/// THE MEASUREMENT, not a check: 10,000 conversations whose rows are shaped like real ones, and
/// a chat of 1,000 turns. `#[ignore]`d because it writes about 60 MB. Run it with
/// `cargo test --release --test it chat_sync::measure -- --ignored --nocapture`.
#[tokio::test]
#[ignore = "a measurement that writes about 60 MB of transcripts"]
async fn measure_ten_thousand_conversations_and_a_long_chat() {
    const WORDS: &[&str] = &[
        "archive",
        "bridge",
        "calendar",
        "dinner",
        "email",
        "flight",
        "garden",
        "house",
        "invoice",
        "journal",
        "kitchen",
        "letter",
        "meeting",
        "notes",
        "order",
        "phone",
        "question",
        "report",
        "schedule",
        "today",
        "update",
        "vault",
        "weather",
        "yesterday",
    ];
    let mut seed = 7u64;
    let mut words = |n: usize| {
        let picked = (0..n).map(|_| {
            seed = seed
                .wrapping_mul(6364136223846793005)
                .wrapping_add(1442695040888963407);
            WORDS[(seed >> 33) as usize % WORDS.len()]
        });
        picked.collect::<Vec<_>>().join(" ")
    };
    let mut f = chats(0);
    // The registry stays in memory: it is written whole on every registration. The change
    // record is on disk, as in life.
    f.cfg.state_dir = None;
    f.restart();
    let record = f.state_dir.join("list-changes.json");
    f.st.list_changes =
        std::sync::Arc::new(ListChanges::new(Some(record.clone()), 90 * 86_400_000));
    let line = |kind: &str, text: &str| {
        json!({"type": kind, "timestamp": "2026-01-01T00:00:00Z", "message": {"content": text}})
            .to_string()
            + "\n"
    };
    let mut newest = String::new();
    for i in 0..10_000u64 {
        let sid = uuid::Uuid::new_v4().to_string();
        newest = uuid::Uuid::new_v4().to_string();
        let text = line("system", &words(600)) + &line("user", &words(30));
        let path = f.proj.join(format!("{sid}.jsonl"));
        std::fs::write(&path, text).unwrap();
        set_mtime_secs(&path, 1_790_000_000 + i * 601);
        f.st.conversations
            .register(&newest, None, 1_790_000_000_000 + i * 601_123);
        f.st.conversations.bind_session(&newest, &sid);
        f.st.titles.set(&newest, &words(5));
    }
    f.st.conversations.register(CHAT, None, 1);
    f.st.conversations.bind_session(CHAT, "long");
    let long: String = (0..500)
        .map(|_| {
            let tool = json!({"type": "user", "message": {"content": [
                {"type": "tool_result", "tool_use_id": "t", "content": words(400)}]}});
            line("user", &words(25)) + &tool.to_string() + "\n" + &line("assistant", &words(180))
        })
        .collect();
    std::fs::write(f.proj.join("long.jsonl"), long).unwrap();

    let show = async |label: &str, uri: &str| {
        let started = Instant::now();
        let (_, plain) = f.raw(uri, false).await;
        let took = started.elapsed();
        let (_, gzip) = f.raw(uri, true).await;
        println!(
            "{label}: {} bytes, {} gzipped, built in {took:?}",
            plain.len(),
            gzip.len()
        );
        serde_json::from_slice::<Value>(&plain).unwrap()
    };
    println!();
    show(
        "full list, first call after a start",
        "/jesse/conversations",
    )
    .await;
    show("full list", "/jesse/conversations").await;
    let body = show(
        "full list with a token",
        "/jesse/conversations?changes_since=",
    )
    .await;
    let changes = format!("/jesse/conversations?changes_since={}", token(&body));
    show("nothing changed", &changes).await;
    f.st.conversations.note_reply(&newest, 1_800_000_000_000);
    let started = Instant::now();
    let body: Value = serde_json::from_slice(&f.raw(&changes, false).await.1).unwrap();
    println!(
        "one new reply, the call that records it: {:?}",
        started.elapsed()
    );
    assert_eq!(ids(&body), [newest.clone()]);
    show("one new reply", &changes).await;
    println!(
        "the change record: {} bytes",
        record.metadata().unwrap().len()
    );
    let chat = format!("/jesse/conversations/{CHAT}/transcript");
    let full = show("history of 1,000 turns", &chat).await;
    assert_eq!(full["turns"].as_array().unwrap().len(), 1_000);
    show("its newest 30", &format!("{chat}?last=30")).await;
}
