import Foundation

// The app's half of the bridge's TIMED REMINDERS: the two buttons on a reminder's
// notification. The bridge owns the reminder (when it fires, what it says, what Done and
// Snooze do to it); the app only ever presses a button on one, by the id the push carried.

/// What the bridge said to a reminder action, for the answers that are FINAL.
///
/// The answers a retry could change are not cases here: a transport failure, a `5xx`, an
/// auth refusal and a rate limit all THROW, and the caller holds the action on the offline
/// queue. Everything that returns is a verdict, and none of them is worth sending again.
public enum ReminderActionResult: Equatable, Sendable {
    /// `2xx`: the bridge took it.
    case applied
    /// `404`: the bridge has no reminder by that id (already done, deleted, or a bridge
    /// that has never heard of it). Terminal by contract — the action is DROPPED.
    case unknownReminder
    /// Any other `4xx`: the bridge understood the request and refused it, in its own words.
    /// Terminal as well: sending the same bytes again earns the same answer.
    case refused(status: Int, message: String)

    /// The per-request deadline. A notification action runs in the background inside a
    /// window of a few seconds; a request that has not answered by then is better queued
    /// than waited on.
    public static let requestTimeout: TimeInterval = 15

    /// Map a status code, throwing for the ones that mean "try again later".
    ///
    /// `401` and `403` throw rather than refuse: they say the PAIRING is wrong, which a
    /// re-pair fixes, and a Done pressed before that is still a Done. `408` and `429` are
    /// a bridge asking to be asked again.
    public static func classify(status: Int, body: String) throws -> ReminderActionResult {
        switch status {
        case 200..<300:
            return .applied
        case 404:
            return .unknownReminder
        case 401, 403, 408, 429:
            throw JesseError.badResponse(status, body)
        case 400..<500:
            return .refused(status: status, message: body)
        default:
            throw JesseError.badResponse(status, body)
        }
    }
}

/// The calls that act on one reminder: a notification's two buttons, the list's Cancel, and
/// a note added or deleted. A seam so the notification handler, the list and the offline
/// queue can be driven by a fake in a test; `JesseBridgeClient` is the one real conformer.
public protocol ReminderActing: Sendable {
    func reminderDone(id: String) async throws -> ReminderActionResult
    func reminderSnooze(id: String, minutes: Int) async throws -> ReminderActionResult
    /// Snooze to an instant (the Reminders list's "Tomorrow 09:00").
    func reminderSnooze(id: String, until: Date) async throws -> ReminderActionResult
    /// `POST /jesse/reminders/{id}/cancel`: it will not fire again.
    func reminderCancel(id: String) async throws -> ReminderActionResult
    /// `POST /jesse/reminders/{id}/notes`: a note written by the owner. Never changes the
    /// reminder itself.
    func reminderAddNote(id: String, text: String, key: String?) async throws -> ReminderActionResult
    /// `DELETE /jesse/reminders/{id}/notes/{noteId}`. A `404` (already gone) is
    /// `.unknownReminder`, which is what was asked for.
    func reminderDeleteNote(id: String, noteId: String) async throws -> ReminderActionResult
}

public extension ReminderActing {
    /// For a conformer that only knows minutes: the same instant, rounded up to a minute.
    func reminderSnooze(id: String, until: Date) async throws -> ReminderActionResult {
        try await reminderSnooze(id: id, minutes: ReminderSnoozeBody.minutes(until: until, now: Date()))
    }
}

extension JesseBridgeClient: ReminderActing {}

/// `POST /jesse/reminders/{id}/snooze`'s body. `until` is sent only for a snooze to an
/// instant, so a ten-minute press is byte for byte what it always was.
///
/// `minutes` beside `until` is for a bridge from before `until` (0.248.0), which reads only
/// `minutes` and refuses anything over a day (`maxMinutes`). So it is capped there: an older
/// bridge snoozes a far "Tomorrow 09:00" by a day rather than refusing the press outright,
/// and a current one ignores `minutes` when `until` is present.
struct ReminderSnoozeBody: Encodable, Sendable {
    let minutes: Int
    let until: String?

    init(minutes: Int) {
        self.minutes = minutes
        self.until = nil
    }

    /// A snooze to `until`, with `minutes` as the same instant rounded up, for a bridge that
    /// predates `until`.
    init(until: Date, now: Date) {
        self.minutes = Self.minutes(until: until, now: now)
        let f = ISO8601DateFormatter()
        f.formatOptions = [.withInternetDateTime]
        self.until = f.string(from: until)
    }

    /// The longest snooze in minutes any bridge accepts (`MAX_SNOOZE_MINUTES`).
    static let maxMinutes = 24 * 60

    /// Whole minutes from `now` to `until`, rounded up, at least one and at most a day.
    static func minutes(until: Date, now: Date) -> Int {
        let raw = (until.timeIntervalSince(now) / 60).rounded(.up)
        guard raw.isFinite else { return 1 }
        return min(maxMinutes, max(1, Int(raw)))
    }
}

/// `POST /jesse/reminders/{id}/notes`'s body.
struct ReminderNoteBody: Encodable, Sendable {
    let text: String
    /// The app's key for the note: the bridge keeps one note per key, so sending it again
    /// after a lost answer adds nothing.
    let clientKey: String?

    enum CodingKeys: String, CodingKey { case text, clientKey = "client_key" }
}
