//! What the chat list and a transcript cost on the wire: gzip when the client asks for it,
//! `304`s across compression, pages, and the two routes that are never compressed.

use crate::common::*;
use crate::integration::{
    artifact_script, artifact_state, conv_fixture, conv_state, own_transcript, set_mtime_secs,
    wait_for_status, write_transcript,
};
use axum::body::Body;
use axum::http::{HeaderMap, Request, StatusCode};
use futures_core::Stream;
use jesse_bridge::*;
use serde_json::Value;
use std::io::Read;
use std::path::PathBuf;
use std::pin::Pin;
use std::time::{Duration, Instant};
use tower::ServiceExt;

/// What an iPhone sends: URLSession adds this header to every request by itself.
const IPHONE_ENCODINGS: &str = "gzip, deflate, br";

/// One authorized GET through the real router, with the bytes as they go on the wire.
async fn get(
    st: &AppState,
    uri: &str,
    headers: &[(&str, &str)],
) -> (StatusCode, HeaderMap, Vec<u8>) {
    let mut b = Request::builder()
        .uri(uri)
        .header("authorization", "Bearer test-token");
    for (k, v) in headers {
        b = b.header(*k, *v);
    }
    let resp = app(st.clone())
        .oneshot(b.body(Body::empty()).unwrap())
        .await
        .unwrap();
    let (status, headers) = (resp.status(), resp.headers().clone());
    let bytes = axum::body::to_bytes(resp.into_body(), usize::MAX)
        .await
        .unwrap();
    (status, headers, bytes.to_vec())
}

fn gunzip(bytes: &[u8]) -> Vec<u8> {
    let mut out = Vec::new();
    flate2::read::GzDecoder::new(bytes)
        .read_to_end(&mut out)
        .expect("a complete gzip body");
    out
}

fn json(bytes: &[u8]) -> Value {
    serde_json::from_slice(bytes).expect("a JSON body")
}

fn ids(body: &Value) -> Vec<String> {
    body["conversations"]
        .as_array()
        .unwrap()
        .iter()
        .map(|c| c["conversation_id"].as_str().unwrap().to_string())
        .collect()
}

/// A home whose files go away with the test.
struct Fixture {
    st: AppState,
    proj: PathBuf,
    roots: Vec<PathBuf>,
}

impl Drop for Fixture {
    fn drop(&mut self) {
        for root in &self.roots {
            let _ = std::fs::remove_dir_all(root);
        }
    }
}

/// `n` conversations with one transcript each, `chat-0` the oldest.
fn chats(n: u64) -> Fixture {
    let (home, vault, proj) = conv_fixture();
    let st = conv_state(&home, &vault);
    for i in 0..n {
        let stem = format!("chat-{i}");
        write_transcript(&proj, &stem, &format!("question number {i}"));
        set_mtime_secs(&proj.join(format!("{stem}.jsonl")), 1_000 + i);
        own_transcript(&st, &stem);
    }
    Fixture {
        st,
        proj,
        roots: vec![home, PathBuf::from(vault)],
    }
}

#[tokio::test]
async fn a_gzip_request_gets_a_smaller_list_that_decompresses_to_the_plain_one() {
    let f = chats(40);
    let (status, plain_headers, plain) = get(&f.st, "/jesse/conversations", &[]).await;
    assert_eq!(status, StatusCode::OK);
    let (status, headers, wire) = get(
        &f.st,
        "/jesse/conversations",
        &[("accept-encoding", IPHONE_ENCODINGS)],
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers["content-encoding"], "gzip");
    assert_eq!(headers["vary"], "accept-encoding");
    assert_eq!(headers["content-type"], "application/json");
    assert!(
        wire.len() * 3 < plain.len(),
        "{} of {} bytes",
        wire.len(),
        plain.len()
    );
    assert_eq!(gunzip(&wire), plain);
    assert_eq!(
        headers["etag"], plain_headers["etag"],
        "the tag is the hash of the uncompressed body either way"
    );
    assert_eq!(
        headers["etag"],
        strong_etag(std::str::from_utf8(&plain).unwrap())
    );
}

#[tokio::test]
async fn a_gzip_request_gets_a_smaller_transcript_that_decompresses_to_the_plain_one() {
    let f = chats(1);
    let line = |i: u32| {
        format!(
            "{{\"type\":\"user\",\"message\":{{\"content\":\"a question asked again, {i}\"}}}}\n"
        )
    };
    std::fs::write(
        f.proj.join("chat-0.jsonl"),
        (0..60).map(line).collect::<String>(),
    )
    .unwrap();
    let uri = format!(
        "/jesse/conversations/{}/transcript",
        orphan_conversation_id("chat-0")
    );
    let (_, plain_headers, plain) = get(&f.st, &uri, &[]).await;
    assert_eq!(json(&plain)["turns"].as_array().unwrap().len(), 60);
    assert!(!plain_headers.contains_key("content-encoding"));
    let (status, headers, wire) = get(&f.st, &uri, &[("accept-encoding", "gzip")]).await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers["content-encoding"], "gzip");
    assert_eq!(headers["vary"], "accept-encoding");
    assert!(wire.len() * 3 < plain.len());
    assert_eq!(gunzip(&wire), plain);
}

/// The exact bytes 0.271.0 sent, written out: no key moved, added or reformatted, and no
/// encoding for a client that did not ask for one.
#[tokio::test]
async fn a_plain_request_gets_the_bytes_it_always_got() {
    let f = chats(1);
    let cid = orphan_conversation_id("chat-0");
    let expected = format!(
        "{{\"conversations\":[{{\"archived\":false,\"archived_updated_ms\":0,\
         \"conversation_id\":\"{cid}\",\"favorite\":false,\"favorite_updated_ms\":0,\
         \"first_message\":\"question number 0\",\"last_modified\":1000,\"last_reply_ms\":0,\
         \"read_through_ms\":0,\"read_updated_ms\":0,\"registered_ms\":0,\
         \"session_id\":\"chat-0\",\"session_ids\":[\"chat-0\"],\"title\":null}}],\"deleted\":[]}}"
    );
    for uri in ["/jesse/conversations", "/jesse/conversations?offset=1"] {
        let (status, headers, body) = get(&f.st, uri, &[]).await;
        assert_eq!(status, StatusCode::OK);
        assert_eq!(String::from_utf8(body).unwrap(), expected, "{uri}");
        assert!(!headers.contains_key("content-encoding"));
    }
    // A large one is plain too, and so is one for a client that refuses gzip.
    let f = chats(40);
    let (_, _, plain) = get(&f.st, "/jesse/conversations", &[]).await;
    let (_, headers, refused) = get(
        &f.st,
        "/jesse/conversations",
        &[("accept-encoding", "gzip;q=0, identity")],
    )
    .await;
    assert!(!headers.contains_key("content-encoding"));
    assert_eq!(plain, refused);
}

#[tokio::test]
async fn a_tag_from_a_compressed_answer_gets_an_empty_304() {
    let f = chats(40);
    for uri in ["/jesse/conversations", "/jesse/conversations?limit=20"] {
        let gzip = ("accept-encoding", IPHONE_ENCODINGS);
        let (_, headers, _) = get(&f.st, uri, &[gzip]).await;
        assert_eq!(headers["content-encoding"], "gzip");
        let etag = headers["etag"].to_str().unwrap();
        for sent in [
            &[gzip, ("if-none-match", etag)][..],
            &[("if-none-match", etag)],
        ] {
            let (status, headers, body) = get(&f.st, uri, sent).await;
            assert_eq!(status, StatusCode::NOT_MODIFIED);
            assert_eq!(headers["etag"], etag);
            assert_eq!(
                headers["vary"], "accept-encoding",
                "a 304 names what the 200 would have varied on"
            );
            assert!(!headers.contains_key("content-encoding"));
            assert!(body.is_empty());
        }
    }
}

/// The turn is still running and nothing more is coming, so a compressor (or anything else
/// that waits for a full buffer) would never let the first event out.
#[tokio::test]
async fn the_live_stream_is_not_compressed_and_its_first_event_arrives_at_once() {
    let st = test_state();
    let id = st.jobs.create();
    st.jobs.stream_register(&id);
    let so_far = "the answer so far, ".repeat(200);
    st.jobs.stream_push_delta(&id, &so_far);
    let mut req = stream_request(Some("Bearer test-token"), &id);
    req.headers_mut()
        .insert("accept-encoding", IPHONE_ENCODINGS.parse().unwrap());
    let resp = app(st.clone()).oneshot(req).await.unwrap();
    assert_eq!(resp.status(), StatusCode::OK);
    assert!(!resp.headers().contains_key("content-encoding"));
    let mut body = resp.into_body().into_data_stream();
    let mut next = async || {
        let chunk = std::future::poll_fn(|cx| Pin::new(&mut body).poll_next(cx));
        let chunk = tokio::time::timeout(Duration::from_secs(10), chunk)
            .await
            .expect("an event while the turn is still running")
            .unwrap()
            .unwrap();
        String::from_utf8(chunk.to_vec()).expect("plain text")
    };
    let first = next().await;
    assert!(first.starts_with("event: reset"), "{first}");
    assert!(first.contains(&so_far));
    st.jobs.stream_push_delta(&id, "and more");
    let second = next().await;
    assert!(second.starts_with("event: delta"), "{second}");
    assert!(second.contains("and more"));
}

/// A text artifact is the case a content type rule alone would get wrong.
#[tokio::test]
async fn artifact_bytes_are_not_compressed() {
    let csv = "date,value\\n".repeat(400);
    let (st, vault, state_dir) = artifact_state(&artifact_script(&[("data.csv", &csv)]));
    let resp = app(st.clone())
        .oneshot(jesse_request(
            Some("Bearer test-token"),
            r#"{"mode":"tell","text":"make me a file"}"#,
        ))
        .await
        .unwrap();
    let job_id = json(body_string(resp).await.as_bytes())["job_id"]
        .as_str()
        .unwrap()
        .to_string();
    let done = wait_for_status(&st, &job_id, "done").await;
    let id = done["artifacts"][0]["id"].as_str().unwrap();
    let (status, headers, body) = get(
        &st,
        &format!("/jesse/artifact/{id}"),
        &[("accept-encoding", "gzip")],
    )
    .await;
    assert_eq!(status, StatusCode::OK);
    assert_eq!(headers["content-type"], "text/csv");
    assert!(!headers.contains_key("content-encoding"));
    assert_eq!(body, "date,value\n".repeat(400).as_bytes());
    let _ = std::fs::remove_dir_all(&vault);
    let _ = std::fs::remove_dir_all(&state_dir);
}

#[tokio::test]
async fn pages_joined_together_are_the_full_list() {
    let f = chats(11);
    // Two chats of the same second, so the tie break is what orders them across a page edge.
    set_mtime_secs(&f.proj.join("chat-7.jsonl"), 1_006);
    let (_, _, full) = get(&f.st, "/jesse/conversations", &[]).await;
    let full = json(&full);
    assert_eq!(ids(&full).len(), 11);
    let mut joined = Vec::new();
    for (offset, more) in [(0, true), (4, true), (8, false)] {
        let uri = format!("/jesse/conversations?limit=4&offset={offset}");
        let (status, _, page) = get(&f.st, &uri, &[]).await;
        assert_eq!(status, StatusCode::OK);
        let page = json(&page);
        assert_eq!(page["total"], 11);
        assert_eq!(page["has_more"], more, "offset {offset}");
        joined.extend(page["conversations"].as_array().unwrap().clone());
    }
    assert_eq!(&joined, full["conversations"].as_array().unwrap());

    // `offset` defaults to 0, and a page that ends exactly at the end has nothing after it.
    let (_, _, all) = get(&f.st, "/jesse/conversations?limit=11", &[]).await;
    assert_eq!(json(&all)["conversations"], full["conversations"]);
    assert_eq!(json(&all)["has_more"], false);
}

#[tokio::test]
async fn since_is_applied_before_the_page_is_cut() {
    let f = chats(10);
    let (_, _, delta) = get(&f.st, "/jesse/conversations?since=1004", &[]).await;
    let (_, _, page) = get(
        &f.st,
        "/jesse/conversations?since=1004&limit=2&offset=1",
        &[],
    )
    .await;
    let page = json(&page);
    assert_eq!(page["total"], 5, "the newer ones, not the whole registry");
    assert_eq!(page["has_more"], true);
    assert_eq!(ids(&page), ids(&json(&delta))[1..3]);
}

#[tokio::test]
async fn a_page_past_the_end_is_empty_and_says_there_is_no_more() {
    let f = chats(3);
    for offset in ["3", "50", "18446744073709551615"] {
        let uri = format!("/jesse/conversations?limit=2&offset={offset}");
        let (status, _, page) = get(&f.st, &uri, &[]).await;
        assert_eq!(status, StatusCode::OK);
        let page = json(&page);
        assert!(ids(&page).is_empty(), "offset {offset}");
        assert_eq!(page["has_more"], false);
        assert_eq!(page["total"], 3);
    }
}

#[tokio::test]
async fn tombstones_are_complete_on_every_page() {
    let f = chats(6);
    for stem in ["chat-0", "chat-5"] {
        let resp = app(f.st.clone())
            .oneshot(conversation_delete_request(
                Some("Bearer test-token"),
                &orphan_conversation_id(stem),
            ))
            .await
            .unwrap();
        assert_eq!(resp.status(), StatusCode::NO_CONTENT);
    }
    let (_, _, full) = get(&f.st, "/jesse/conversations", &[]).await;
    let deleted = json(&full)["deleted"].clone();
    assert_eq!(deleted.as_array().unwrap().len(), 2);
    for offset in [0, 2, 4, 90] {
        let uri = format!("/jesse/conversations?limit=2&offset={offset}");
        let (_, _, page) = get(&f.st, &uri, &[]).await;
        let page = json(&page);
        assert_eq!(page["deleted"], deleted, "offset {offset}");
        assert_eq!(page["total"], 4);
    }
}

/// The requests whose log lines `every_answer_logs_its_cost_once` reads. Its own test because
/// the lines go to the process's stderr: that test runs this one in a child process.
#[tokio::test]
#[ignore = "run by every_answer_logs_its_cost_once, which reads what it prints"]
async fn answers_for_the_log() {
    let f = chats(3);
    let (_, headers, body) = get(&f.st, "/jesse/conversations", &[]).await;
    println!("LIST BYTES {}", body.len());
    let etag = headers["etag"].to_str().unwrap();
    let gzip = ("accept-encoding", "gzip");
    let same = [("if-none-match", etag), gzip];
    get(&f.st, "/jesse/conversations", &same).await;
    let (_, _, body) = get(&f.st, "/jesse/conversations?limit=2", &[]).await;
    println!("PAGE BYTES {}", body.len());
    let cid = orphan_conversation_id("chat-0");
    let transcript = format!("/jesse/conversations/{cid}/transcript");
    let (_, _, body) = get(&f.st, &transcript, &[]).await;
    println!("TRANSCRIPT BYTES {}", body.len());

    // Refused before anything is built, each at a different step.
    let unknown = orphan_conversation_id("nobody");
    for uri in [
        "/jesse/conversations?limit=private",
        "/jesse/conversations/private/transcript",
        &format!("/jesse/conversations/{unknown}/transcript"),
    ] {
        get(&f.st, uri, &[]).await;
    }
    let resp = app(f.st.clone())
        .oneshot(conversations_request(Some("Bearer private"), None, None))
        .await
        .unwrap();
    assert_eq!(resp.status(), StatusCode::UNAUTHORIZED);
    let busy = AppState::new(Config {
        rate_per_min: 1,
        ..test_config()
    });
    get(&busy, "/jesse/conversations", &[]).await;
    get(&busy, "/jesse/conversations", &[]).await;
}

/// The real log of the real router: one line per answer, refused ones included, with the size
/// before compression and nothing a client or a conversation supplied.
#[test]
fn every_answer_logs_its_cost_once() {
    let out = std::process::Command::new(std::env::current_exe().unwrap())
        .args(["chat_lists::answers_for_the_log", "--exact"])
        .args(["--ignored", "--nocapture", "--test-threads=1"])
        .output()
        .unwrap();
    let stdout = String::from_utf8(out.stdout).unwrap();
    let stderr = String::from_utf8(out.stderr).unwrap();
    assert!(out.status.success(), "{stdout}{stderr}");
    let size = |label: &str| {
        let after = stdout.split(label).nth(1).expect(label);
        after.split_whitespace().next().unwrap().to_string()
    };
    let (list, page) = (size("LIST BYTES "), size("PAGE BYTES "));
    let transcript = size("TRANSCRIPT BYTES ");
    let logged: Vec<(&str, &str)> = stderr
        .lines()
        .filter_map(|l| l.strip_prefix("jesse-bridge: answered GET "))
        .map(|l| l.rsplit_once(" ms=").expect("a time"))
        .collect();
    for (line, ms) in &logged {
        assert!(ms.parse::<u64>().is_ok(), "{line} ms={ms}");
    }
    let lines: Vec<&str> = logged.iter().map(|(line, _)| *line).collect();
    let one = "/jesse/conversations/:conversation_id/transcript";
    let built = [
        format!("/jesse/conversations status=200 items=3 bytes={list}"),
        format!("/jesse/conversations status=304 items=3 bytes={list}"),
        format!("/jesse/conversations status=200 items=2 bytes={page}"),
        format!("{one} status=200 items=1 bytes={transcript}"),
    ];
    assert_eq!(lines[..4], built, "{stderr}");
    let refused: Vec<&str> = lines[4..]
        .iter()
        .map(|l| l.split(" bytes=").next().unwrap())
        .collect();
    let list_status = |s: u16| format!("/jesse/conversations status={s} items=0");
    let one_status = |s: u16| format!("{one} status={s} items=0");
    assert_eq!(
        refused,
        [
            list_status(400),
            one_status(400),
            one_status(404),
            list_status(401),
            list_status(200),
            list_status(429),
        ],
        "{stderr}"
    );
    for private in ["private", "question number", "test-token", "chat-0"] {
        assert!(!lines.iter().any(|l| l.contains(private)), "{private}");
    }
}

/// THE MEASUREMENT, not a check: 3,000 conversations whose transcripts are shaped like real
/// ones (about 70 KB, the first user turn some 9 KB in). `#[ignore]`d because it writes about
/// 200 MB. Run it with
/// `cargo test --release --test it chat_lists::measure -- --ignored --nocapture`.
#[tokio::test]
#[ignore = "a measurement that writes about 200 MB of transcripts"]
async fn measure_three_thousand_conversations() {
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
    let f = chats(0);
    let row = |kind: &str, text: &str| {
        format!("{{\"type\":\"{kind}\",\"message\":{{\"content\":\"{text}\"}}}}\n")
    };
    for i in 0..3_000u64 {
        // Session ids are UUIDs in life, and random ids are what gzip cannot shrink.
        let sid = uuid::Uuid::new_v4().to_string();
        let cid = uuid::Uuid::new_v4().to_string();
        let mut text = row("system", &words(1_200));
        text.push_str(&row("user", &words(30)));
        while text.len() < 70 * 1024 {
            text.push_str(&row("assistant", &words(300)));
        }
        let path = f.proj.join(format!("{sid}.jsonl"));
        std::fs::write(&path, text).unwrap();
        set_mtime_secs(&path, 1_790_000_000 + i * 601);
        f.st.conversations
            .register(&cid, None, 1_790_000_000_000 + i * 601_123);
        f.st.conversations.bind_session(&cid, &sid);
        f.st.titles.set(&cid, &words(5));
    }
    let list = |label: &str| {
        let started = Instant::now();
        let n = list_conversations(
            &f.proj,
            &f.st.conversations,
            None,
            &f.st.titles,
            &f.st.flags,
        );
        println!(
            "list_conversations, {label}: {} rows in {:?}",
            n.len(),
            started.elapsed()
        );
    };
    list("first call");
    list("second call");
    list("third call");
    let gzip = [("accept-encoding", "gzip")];
    for (label, uri, headers) in [
        ("plain", "/jesse/conversations", &[][..]),
        ("gzip", "/jesse/conversations", &gzip[..]),
        ("gzip, limit=50", "/jesse/conversations?limit=50", &gzip[..]),
    ] {
        let started = Instant::now();
        let (_, _, body) = get(&f.st, uri, headers).await;
        println!("{label}: {} bytes in {:?}", body.len(), started.elapsed());
    }
}
