use crate::*;
use std::collections::HashSet;

// ---- What changed in the conversation list -----------------------------------
//
// The list's `ETag` covers the whole body, so one new reply makes a client download every row
// again. This store lets it ask for the rows that changed since the last time it asked.
//
// Every conversation has a CHANGE NUMBER. When the list is built for a client that wants to
// follow it, each row is hashed and compared with the hash last recorded: a new or different
// row gets the next number. So a row counts as changed whatever changed it (a reply, a title, a
// flag, a transcript swept away, a field a newer bridge added), and no writer has to remember
// to say so. A token is then "everything up to number N".
//
// THREE RULES KEEP A TOKEN FROM SKIPPING A CHANGE:
//
//   - The list is read, compared and numbered under ONE lock. Were two requests to read first
//     and number later, the slower one could hand out a token that stands for a row it never
//     had.
//   - A token never stands for a number that is not on disk yet. After a crash the record would
//     give that number out again, to another row.
//   - A token is good only if this record gave its number out. Numbers start at the clock (unix
//     millis) whenever it is ahead of the last one, so a record put back from an old copy goes on
//     ABOVE every number it had given out before, and the numbers it no longer knows of stay
//     unknown. A client that holds one of those gets the whole list: a row that has gone back to
//     what the copy says would not look changed.
//
// The file `<state_dir>/list-changes.json` holds ids, hashes and numbers, never a title or any
// text. Without a state directory the record lives as long as the process, and a restart costs
// each client one full list.

/// A token names its record, the last change number it covers, and the hour it was given out.
/// The hour is what tells that deletions may have been forgotten since (see
/// [`deletion_retention_ms`]); an hour, not a millisecond, so that an unchanged list has an
/// unchanged answer.
#[derive(PartialEq, Debug)]
struct SyncToken<'a> {
    record: &'a str,
    seq: u64,
    hour: u64,
}

const HOUR_MS: u64 = 60 * 60 * 1000;

/// How many runs of numbers a record remembers giving out. One list build that found a change
/// adds one run, so this is weeks of use; a token from before them costs one full list.
const ISSUED_RUNS: usize = 4096;

impl<'a> SyncToken<'a> {
    fn parse(token: &'a str) -> Option<Self> {
        let mut parts = token.split('.');
        let (Some(record), Some(seq), Some(hour), None) =
            (parts.next(), parts.next(), parts.next(), parts.next())
        else {
            return None;
        };
        Some(SyncToken {
            record,
            seq: seq.parse().ok()?,
            hour: hour.parse().ok()?,
        })
    }
}

/// The numbered rows as of one build of the list.
struct Record {
    /// Random, and new for every record that starts from nothing.
    id: String,
    /// The highest number given out.
    last: u64,
    /// The runs of numbers given out, first and last of each, oldest first.
    issued: Vec<(u64, u64)>,
    /// The highest number known to be on disk.
    saved: u64,
    /// Conversation id to its row's change number and hash.
    rows: HashMap<String, (u64, String)>,
}

/// One list answer for a client that follows the list.
pub struct ListChangesAnswer {
    pub rows: Vec<ConversationSummary>,
    /// The ordinary list, because the token could not be used. Otherwise only what changed.
    pub full: bool,
    pub sync_token: String,
    /// How many rows there were before the page was cut.
    pub total: usize,
    pub has_more: bool,
}

/// The change numbers of the conversation list. Shared behind an `Arc` in `AppState`.
pub struct ListChanges {
    record: Mutex<Record>,
    path: Option<PathBuf>,
    /// How long deletions are remembered, and so how long a token is good for.
    retention_ms: u64,
}

impl ListChanges {
    /// Load the record a previous run left. A missing or damaged file starts a new record, and
    /// no token given out by the old one is valid in it.
    pub fn new(path: Option<PathBuf>, retention_ms: u64) -> Self {
        let record = path
            .as_deref()
            .and_then(load_record)
            .unwrap_or_else(|| Record {
                id: random_hex(),
                last: 0,
                issued: Vec::new(),
                saved: 0,
                rows: HashMap::new(),
            });
        ListChanges {
            record: Mutex::new(record),
            path,
            retention_ms,
        }
    }

    /// Build the list with `build` and answer a client holding `token` (empty for none yet).
    ///
    /// With a token that can be used, the answer is the rows changed after it, in the order they
    /// changed, cut to `page.limit`; each page ends on a token to go on from. Otherwise it is
    /// the ordinary list, cut to `page`.
    ///
    /// Requests take turns here, `build` included (see the rules above).
    pub fn answer(
        &self,
        token: &str,
        page: Option<Page>,
        now_ms: u64,
        build: impl FnOnce() -> Vec<ConversationSummary>,
    ) -> ListChangesAnswer {
        let mut record = self.record.lock_ok();
        let rows = build();
        self.number(&mut record, &rows, now_ms);

        let Page { limit, offset } = page.unwrap_or(Page {
            limit: usize::MAX,
            offset: 0,
        });
        let give = |seq: u64| {
            let seq = seq.min(record.saved);
            format!("{}.{seq}.{}", record.id, now_ms / HOUR_MS)
        };
        let Some(since) = self.usable(&record, token, now_ms) else {
            let total = rows.len();
            let rows: Vec<_> = rows.into_iter().skip(offset).take(limit).collect();
            return ListChangesAnswer {
                full: true,
                sync_token: give(record.last),
                total,
                has_more: offset.saturating_add(rows.len()) < total,
                rows,
            };
        };
        let mut changed: Vec<(u64, ConversationSummary)> = rows
            .into_iter()
            .map(|row| (record.rows[&row.conversation_id].0, row))
            .filter(|(seq, _)| *seq > since)
            .collect();
        changed.sort_by_key(|(seq, _)| *seq);
        let total = changed.len();
        // A page of nothing would never get anywhere.
        changed.truncate(limit.max(1));
        let has_more = changed.len() < total;
        let covers = match changed.last() {
            Some((seq, _)) if has_more => *seq,
            _ => record.last,
        };
        ListChangesAnswer {
            rows: changed.into_iter().map(|(_, row)| row).collect(),
            full: false,
            sync_token: give(covers),
            total,
            has_more,
        }
    }

    /// The change number to answer from, or `None` when the token says nothing reliable.
    fn usable(&self, record: &Record, token: &str, now_ms: u64) -> Option<u64> {
        let token = SyncToken::parse(token)?;
        let age = now_ms.checked_sub(token.hour.checked_mul(HOUR_MS)?)?;
        // Zero is before every number, so it hides nothing.
        let known = token.seq == 0
            || (record.issued.iter()).any(|(first, last)| (*first..=*last).contains(&token.seq));
        (token.record == record.id && known && age <= self.retention_ms).then_some(token.seq)
    }

    /// Give every new or different row the next number, and put the record on disk if anything
    /// moved or an earlier write failed.
    fn number(&self, record: &mut Record, rows: &[ConversationSummary], now_ms: u64) {
        let mut moved = false;
        // Newest first in, so the newest gets the highest number.
        for row in rows.iter().rev() {
            let hash = row_hash(row);
            match record.rows.get(&row.conversation_id) {
                Some((_, held)) if *held == hash => continue,
                _ => {}
            }
            let next = now_ms.max(record.last + 1);
            match record.issued.last_mut() {
                Some((_, last)) if *last + 1 == next => *last = next,
                _ => record.issued.push((next, next)),
            }
            record.last = next;
            record
                .rows
                .insert(row.conversation_id.clone(), (record.last, hash));
            moved = true;
        }
        let forgotten = record.issued.len().saturating_sub(ISSUED_RUNS);
        record.issued.drain(..forgotten);
        if record.rows.len() > rows.len() {
            let listed: HashSet<&str> = rows.iter().map(|r| r.conversation_id.as_str()).collect();
            record.rows.retain(|id, _| listed.contains(id.as_str()));
            moved = true;
        }
        let Some(path) = &self.path else {
            record.saved = record.last;
            return;
        };
        if moved || record.saved < record.last {
            let value = json!({
                "v": 1, "record": record.id, "last": record.last,
                "issued": record.issued, "rows": record.rows,
            });
            match write_atomic(path, value.to_string().as_bytes()) {
                Ok(()) => record.saved = record.last,
                Err(e) => eprintln!("warning: could not persist the list changes: {e}"),
            }
        }
    }
}

/// What a row hashes to: 64 bits of the SHA-256 of what a client would be sent.
fn row_hash(row: &ConversationSummary) -> String {
    let text = serde_json::to_string(row).unwrap_or_default();
    let mut hash = sha256_hex(text.as_bytes());
    hash.truncate(16);
    hash
}

/// The record on disk, all of it or nothing: a row left out would look like a new one, but a
/// wrong `last` would let a number be given out twice.
fn load_record(path: &Path) -> Option<Record> {
    #[derive(Deserialize)]
    struct Stored {
        v: u32,
        record: String,
        last: u64,
        issued: Vec<(u64, u64)>,
        rows: HashMap<String, (u64, String)>,
    }
    let text = std::fs::read_to_string(path).ok()?;
    let stored: Stored = serde_json::from_str(&text).ok()?;
    (stored.v == 1 && !stored.record.is_empty()).then_some(Record {
        id: stored.record,
        last: stored.last,
        issued: stored.issued,
        saved: stored.last,
        rows: stored.rows,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    const DAY_MS: u64 = 24 * HOUR_MS;

    fn row(id: &str, title: &str) -> ConversationSummary {
        ConversationSummary {
            conversation_id: id.to_string(),
            session_id: None,
            session_ids: Vec::new(),
            last_modified: 0,
            first_message: None,
            title: Some(title.to_string()),
            favorite: false,
            favorite_updated_ms: 0,
            archived: false,
            archived_updated_ms: 0,
            last_reply_ms: 0,
            read_through_ms: 0,
            read_updated_ms: 0,
            registered_ms: 0,
            sent_for: None,
        }
    }

    /// While the record cannot be written, no token may stand for a number that a restart would
    /// give out again. The same rows come twice instead.
    #[test]
    fn a_token_never_covers_what_is_not_on_disk() {
        let dir = std::env::temp_dir().join(format!("jesse-changes-{}", random_hex()));
        let path = dir.join("list-changes.json");
        let changes = ListChanges::new(Some(path.clone()), DAY_MS);
        let ask = |changes: &ListChanges, token: &str, title: &str, now_ms: u64| {
            changes.answer(token, None, now_ms, || {
                vec![row("a", title), row("b", "same")]
            })
        };
        let start = ask(&changes, "", "one", 1_000);
        assert!(start.full);

        // A directory where the file goes: the rename fails.
        std::fs::remove_file(&path).unwrap();
        std::fs::create_dir(&path).unwrap();
        for _ in 0..2 {
            let answer = ask(&changes, &start.sync_token, "two", 2_000);
            assert_eq!(answer.rows, [row("a", "two")]);
            assert_eq!(answer.sync_token, start.sync_token);
        }

        std::fs::remove_dir(&path).unwrap();
        let answer = ask(&changes, &start.sync_token, "two", 3_000);
        assert_ne!(
            answer.sync_token, start.sync_token,
            "and then it is written"
        );
        let restarted = ListChanges::new(Some(path), DAY_MS);
        let answer = ask(&restarted, &answer.sync_token, "two", 4_000);
        assert!(!answer.full && answer.rows.is_empty());
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// The record does not grow for ever, and forgetting a run costs a full list, not a change.
    #[test]
    fn only_so_many_runs_of_numbers_are_remembered() {
        let changes = ListChanges::new(None, DAY_MS);
        let ask = |token: &str, i: u64| {
            changes.answer(token, None, DAY_MS + i * 10, || {
                vec![row("a", &i.to_string())]
            })
        };
        let first = ask("", 0).sync_token;
        let mut at = String::new();
        for i in 1..=ISSUED_RUNS as u64 {
            at = ask("", i).sync_token;
        }
        let i = ISSUED_RUNS as u64;
        assert_eq!(changes.record.lock_ok().issued.len(), ISSUED_RUNS);
        assert!(!ask(&at, i).full);
        assert!(ask(&first, i).full);
    }

    #[test]
    fn a_token_lasts_as_long_as_deletions_are_remembered() {
        let changes = ListChanges::new(None, 2 * DAY_MS);
        let ask = |token: &str, now_ms| changes.answer(token, None, now_ms, || vec![row("a", "x")]);
        let start = 100 * DAY_MS;
        let token = ask("", start).sync_token;
        assert!(!ask(&token, start + 2 * DAY_MS).full);
        assert!(ask(&token, start + 2 * DAY_MS + 1).full);
    }
}
