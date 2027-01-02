//! Reading a run's `stream.jsonl`: Claude Code's `--output-format stream-json` events, one per
//! line. Turned into readable lines (the assistant's text, one line per tool call, never raw
//! JSON and never a tool's output), and searched for the last `result` event.

use std::io::Read as _;
use std::path::Path;

use serde_json::Value;

/// The whole stream, from `stream.jsonl` or, once compressed, `stream.jsonl.gz`.
pub fn read_stream(run_dir: &Path) -> String {
    if let Ok(text) = std::fs::read_to_string(run_dir.join("stream.jsonl")) {
        return text;
    }
    let gz = run_dir.join("stream.jsonl.gz");
    if gz.is_file() {
        if let Ok(mut child) = std::process::Command::new("gzip")
            .arg("-dc")
            .arg(&gz)
            .stdout(std::process::Stdio::piped())
            .spawn()
        {
            let mut out = String::new();
            if let Some(mut so) = child.stdout.take() {
                let _ = so.read_to_string(&mut out);
            }
            let _ = child.wait();
            return out;
        }
    }
    String::new()
}

/// The stream from byte `offset` on (one round's events).
pub fn read_stream_from(run_dir: &Path, offset: u64) -> String {
    let all = read_stream(run_dir);
    let at = (offset as usize).min(all.len());
    // Never split a UTF-8 sequence: back up to a char boundary.
    let mut at = at;
    while at > 0 && !all.is_char_boundary(at) {
        at -= 1;
    }
    all[at..].to_string()
}

/// The text of the last `result` event, when it has one (an Antigravity author's carries it as
/// `result.response`); on a Codex author's stream (`codex exec --json`), its last agent message.
pub fn last_result(stream: &str) -> Option<String> {
    stream
        .lines()
        .rev()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .filter_map(|v| {
            if let Some(a) = v.get("result").and_then(|r| r.get("response")) {
                return a.as_str().map(str::to_string);
            }
            let result = v.get("type").and_then(Value::as_str) == Some("result");
            let text = v.get("result").and_then(Value::as_str).map(str::to_string);
            text.filter(|_| result)
        })
        .find(|s| !s.trim().is_empty())
        .or_else(|| {
            stream
                .lines()
                .rev()
                .filter_map(|l| serde_json::from_str::<Value>(l).ok())
                .filter_map(|v| {
                    codex_item(&v)
                        .filter(|(k, _)| *k == "agent_message")
                        .map(|(_, t)| t)
                })
                .find(|s| !s.trim().is_empty())
        })
}

/// A Codex `item.completed` event: its item type, and its text (an agent message), command (a
/// command) or first changed path (a file change).
fn codex_item(v: &Value) -> Option<(&str, String)> {
    if v.get("type").and_then(Value::as_str) != Some("item.completed") {
        return None;
    }
    let item = v.get("item")?;
    let kind = item.get("type").and_then(Value::as_str)?;
    let s = |k: &str| item.get(k).and_then(Value::as_str).map(str::to_string);
    let detail = match kind {
        "agent_message" => s("text"),
        "command_execution" => s("command"),
        "file_change" => item
            .get("changes")
            .and_then(Value::as_array)
            .and_then(|c| c.first())
            .and_then(|c| c.get("path"))
            .and_then(Value::as_str)
            .map(short_path),
        _ => None,
    }?;
    Some((kind, detail))
}

/// An Antigravity `step_update`: text as it is written, into `text` until its step is done, and one
/// line for a finished tool call.
fn antigravity_step(v: &Value, text: &mut String, out: &mut Vec<String>) {
    let Some(step) = v.get("step_update") else {
        return;
    };
    let s = |v: &Value, k: &str| v.get(k).and_then(Value::as_str).map(str::to_string);
    if let Some(d) = s(step, "text_delta") {
        text.push_str(&d);
    }
    if s(step, "state").as_deref() == Some("ACTIVE") {
        return;
    }
    out.extend(
        std::mem::take(text)
            .lines()
            .filter(|l| !l.trim().is_empty())
            .map(str::to_string),
    );
    let Some(tool) = s(step, "tool_name") else {
        return;
    };
    let Some(name) = crate::antigravity_tool_name(&tool, &[]) else {
        return;
    };
    let p = &step["tool_info"]["parameters"];
    let input = match name.as_str() {
        "Bash" => serde_json::json!({ "command": s(p, "CommandLine") }),
        _ => serde_json::json!({ "file_path": s(p, "Path") }),
    };
    out.push(tool_line(&name, &input));
}

/// The session id the stream's `init` event names, if any.
pub fn session_of(stream: &str) -> Option<String> {
    stream
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .find_map(|v| {
            v.get("session_id")
                .and_then(Value::as_str)
                .map(str::to_string)
        })
}

/// One line for a tool call: `Bash: cargo test`, `Edit: bridge/src/x.rs`.
fn tool_line(name: &str, input: &Value) -> String {
    let s = |k: &str| input.get(k).and_then(Value::as_str).map(str::to_string);
    let detail = match name {
        "Bash" => s("command"),
        "Read" | "Edit" | "Write" | "MultiEdit" | "NotebookEdit" => s("file_path")
            .or_else(|| s("notebook_path"))
            .map(|p| short_path(&p)),
        "Grep" | "Glob" => s("pattern"),
        "WebFetch" => s("url"),
        "WebSearch" => s("query"),
        "Task" | "Agent" => s("description"),
        _ => None,
    };
    match detail {
        Some(d) => {
            let first = d.lines().next().unwrap_or("").trim();
            let first: String = first.chars().take(200).collect();
            format!("{name}: {first}")
        }
        None => name.to_string(),
    }
}

/// A path inside a run's worktree, shown relative to it.
fn short_path(p: &str) -> String {
    match p.find("/worktree/") {
        Some(i) => p[i + "/worktree/".len()..].to_string(),
        None => p.to_string(),
    }
}

/// Readable lines from a stream: the assistant's text, line by line, and one line per tool
/// call. Tool results, system events and anything unparseable are left out.
pub fn readable_lines(stream: &str) -> Vec<String> {
    let mut out = Vec::new();
    let mut streaming = String::new();
    for line in stream.lines() {
        let Ok(v) = serde_json::from_str::<Value>(line) else {
            continue;
        };
        antigravity_step(&v, &mut streaming, &mut out);
        // A Codex author's events, in the same shape: its text, and one line per command or
        // edit.
        if let Some((kind, d)) = codex_item(&v) {
            match kind {
                "agent_message" => out.extend(
                    d.lines()
                        .filter(|l| !l.trim().is_empty())
                        .map(str::to_string),
                ),
                "command_execution" => {
                    out.push(tool_line("Bash", &serde_json::json!({ "command": d })))
                }
                _ => out.push(format!("Edit: {d}")),
            }
            continue;
        }
        if v.get("type").and_then(Value::as_str) != Some("assistant") {
            continue;
        }
        let Some(content) = v
            .get("message")
            .and_then(|m| m.get("content"))
            .and_then(Value::as_array)
        else {
            continue;
        };
        for c in content {
            match c.get("type").and_then(Value::as_str) {
                Some("text") => {
                    if let Some(t) = c.get("text").and_then(Value::as_str) {
                        out.extend(
                            t.lines()
                                .filter(|l| !l.trim().is_empty())
                                .map(str::to_string),
                        );
                    }
                }
                Some("tool_use") => {
                    let name = c.get("name").and_then(Value::as_str).unwrap_or("tool");
                    let input = c.get("input").cloned().unwrap_or(Value::Null);
                    out.push(tool_line(name, &input));
                }
                _ => {}
            }
        }
    }
    out
}

/// The last `n` readable lines.
pub fn tail_readable(stream: &str, n: usize) -> Vec<String> {
    let lines = readable_lines(stream);
    lines[lines.len().saturating_sub(n)..].to_vec()
}

/// What [`usage_limit`] found: the round ended on the plan's usage limit.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UsageLimit {
    /// When the limit resets, in epoch milliseconds, if the event says.
    pub resets_at_ms: Option<u64>,
}

/// The value marking a refusal by the account's own usage limit, on Claude Code 2.1.319.
pub const USAGE_LIMIT_REACHED: &str = "usage_limit_reached";

/// `resetsAt` is epoch seconds in `rate_limit_info`; a value already in milliseconds is kept.
fn resets_ms(info: &Value) -> Option<u64> {
    let t = info.get("resetsAt").and_then(Value::as_u64)?;
    Some(if t >= 100_000_000_000 { t } else { t * 1000 })
}

/// Whether one round's stream ended on the plan's usage limit, and when it resets.
///
/// Matched on the structured fields Claude Code 2.1.319 writes in `--output-format
/// stream-json`, never on the prose: when the account's usage limit refuses a request, the
/// round's last `assistant` event carries `"error": "rate_limit"`, `"is_api_error_message":
/// true`, `"api_error": "usage_limit_reached"` and `"api_error_params": {"rate_limit_info":
/// {"status": "rejected", "resetsAt": <epoch seconds>, "rateLimitType": …}}`, and the session
/// ends with a `result` event whose `is_error` is true (carrying `api_error` too when the CLI
/// copies it). The CLI's own schema documents `usage_limit_reached` as the one kind for "the
/// account's own usage limit, a plan limit (session, weekly or per-model) or a spend cap", and
/// says the other refusals that share `error: "rate_limit"` (a server throttle, a policy) never
/// carry it. The fixture is `tests/fixtures/hostrun/usage-limit.jsonl`.
///
/// The reset is the error event's `rate_limit_info.resetsAt`, else the last `rate_limit_event`
/// of the round whose status is `rejected`, else unknown.
pub fn usage_limit(stream: &str) -> Option<UsageLimit> {
    let events: Vec<Value> = stream
        .lines()
        .filter_map(|l| serde_json::from_str::<Value>(l).ok())
        .collect();
    let kind = |v: &Value| v.get("type").and_then(Value::as_str).map(str::to_string);
    let result = events
        .iter()
        .rev()
        .find(|v| kind(v).as_deref() == Some("result"))?;
    if result.get("is_error").and_then(Value::as_bool) != Some(true) {
        return None;
    }
    let is_limit =
        |v: &Value| v.get("api_error").and_then(Value::as_str) == Some(USAGE_LIMIT_REACHED);
    let error_event = events
        .iter()
        .rev()
        .find(|v| kind(v).as_deref() == Some("assistant") && is_limit(v));
    if !is_limit(result) && error_event.is_none() {
        return None;
    }
    let from_error = [error_event, Some(result)]
        .into_iter()
        .flatten()
        .find_map(|v| {
            v.get("api_error_params")
                .and_then(|p| p.get("rate_limit_info"))
                .and_then(resets_ms)
        });
    let from_event = || {
        events.iter().rev().find_map(|v| {
            if kind(v).as_deref() != Some("rate_limit_event") {
                return None;
            }
            let info = v.get("rate_limit_info")?;
            if info.get("status").and_then(Value::as_str) != Some("rejected") {
                return None;
            }
            resets_ms(info)
        })
    };
    Some(UsageLimit {
        resets_at_ms: from_error.or_else(from_event),
    })
}

/// The reset a refusal's own words name, in epoch milliseconds: what follows its `resets`, as
/// the Claude CLI prints it on a refused cloud run (`resets Dec 3, 9am (UTC)`, `resets 8pm
/// (UTC)`, `resets 6pm`). The zone in brackets is `UTC` or an IANA name; with none, the
/// bridge's own zone, as [`usage_limit`]'s reading of the Studio's runs assumes. A time with no
/// date is its next occurrence after `now_ms`; a date with no year is this year's, else next
/// year's when this year's is more than two days gone. `None` when the text names no reset this reads.
pub fn reset_in_text(text: &str, now_ms: u64) -> Option<u64> {
    let lower = text.to_ascii_lowercase();
    let at = lower.find("resets ")?;
    let rest = text[at + "resets ".len()..]
        .split(['·', '\n'])
        .next()?
        .trim();
    let (when, zone) = match rest.split_once('(') {
        Some((w, z)) => (w.trim(), z.split(')').next().map(str::trim)),
        None => (rest, None),
    };
    let (month_day, clock) = parse_when(when)?;
    match zone {
        None | Some("") => resolve(&chrono::Local, month_day, clock, now_ms),
        Some(z) if z.eq_ignore_ascii_case("utc") || z.eq_ignore_ascii_case("gmt") => {
            resolve(&chrono::Utc, month_day, clock, now_ms)
        }
        Some(z) => match z.parse::<chrono_tz::Tz>() {
            Ok(tz) => resolve(&tz, month_day, clock, now_ms),
            Err(_) => resolve(&chrono::Local, month_day, clock, now_ms),
        },
    }
}

const MONTHS: [&str; 12] = [
    "jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec",
];

/// A month and day, or an hour and minute.
type Pair = (u32, u32);

/// `Dec 3, 9am`, `9:30pm`, `18:00`: the optional month and day, then the hour and minute.
fn parse_when(when: &str) -> Option<(Option<Pair>, Pair)> {
    let words: Vec<String> = when
        .split(|c: char| c.is_whitespace() || c == ',')
        .filter(|w| !w.is_empty() && !w.eq_ignore_ascii_case("at") && !w.eq_ignore_ascii_case("on"))
        .map(str::to_ascii_lowercase)
        .collect();
    let mut rest = words.as_slice();
    let mut month_day = None;
    if let Some(first) = rest.first() {
        let month = MONTHS
            .iter()
            .position(|m| first.starts_with(m) && first.chars().all(|c| c.is_ascii_alphabetic()));
        if let Some(m) = month {
            let day: u32 = rest.get(1)?.trim_end_matches('.').parse().ok()?;
            month_day = Some((m as u32 + 1, day));
            rest = &rest[2..];
        }
    }
    let clock = rest.join("");
    let clock = clock.trim_end_matches('.');
    let (digits, half) = if let Some(d) = clock.strip_suffix("am") {
        (d, Some(false))
    } else if let Some(d) = clock.strip_suffix("pm") {
        (d, Some(true))
    } else {
        (clock, None)
    };
    let (h, m) = match digits.split_once(':') {
        Some((h, m)) => (h.parse::<u32>().ok()?, m.parse::<u32>().ok()?),
        None if half.is_some() => (digits.parse::<u32>().ok()?, 0),
        None => return None,
    };
    let h = match half {
        Some(pm) if (1..=12).contains(&h) => h % 12 + if pm { 12 } else { 0 },
        Some(_) => return None,
        None => h,
    };
    (h < 24 && m < 60).then_some((month_day, (h, m)))
}

/// The instant `clock` (on `month_day`, else its next occurrence) in `tz`, after `now_ms`.
fn resolve<Tz: chrono::TimeZone>(
    tz: &Tz,
    month_day: Option<(u32, u32)>,
    (h, m): (u32, u32),
    now_ms: u64,
) -> Option<u64> {
    use chrono::Datelike;
    let today = tz
        .timestamp_millis_opt(now_ms as i64)
        .single()?
        .date_naive();
    let at = |d: chrono::NaiveDate| -> Option<u64> {
        let t = tz
            .from_local_datetime(&d.and_hms_opt(h, m, 0)?)
            .earliest()?;
        u64::try_from(t.timestamp_millis()).ok()
    };
    match month_day {
        None => {
            let t = at(today)?;
            if t > now_ms {
                Some(t)
            } else {
                at(today.succ_opt()?)
            }
        }
        Some((mo, d)) => {
            let t = at(chrono::NaiveDate::from_ymd_opt(today.year(), mo, d)?)?;
            // A reset just gone is kept (the caller then waits its usual hour); one long gone
            // is next year's, as `Jan 2` read on Dec 30 is.
            if t.saturating_add(2 * 24 * 60 * 60 * 1000) > now_ms {
                Some(t)
            } else {
                at(chrono::NaiveDate::from_ymd_opt(today.year() + 1, mo, d)?)
            }
        }
    }
}
