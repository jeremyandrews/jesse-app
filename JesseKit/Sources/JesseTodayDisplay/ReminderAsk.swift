import Foundation
import JesseAsk
import JesseCore
import JesseNetworking

// DISCUSS on a reminder (RM5): the `AskContext` a reminder opens a conversation with, through
// the same Ask path the Health and Ops screens use (`AskOpener` on the iPhone, `MacAskOpener`
// on the Mac). It stages, never fires.
//
// What differs from a Health or Ops ask is identity and its lifetime. A reading is a moment:
// tomorrow's is a different reading, so it resumes only today's conversation. A reminder is a
// standing thing, so its key is the reminder's id alone (no date in it) and its domain resumes
// across days: Discuss on the same reminder next week reopens the same conversation, with a
// fresh snapshot attached, unless the owner archived it.

public enum ReminderAsk {

    /// The domain key every reminder's ask lives under.
    public static let domainKey = "reminder"

    /// The constant range key. A reminder's ask is not a reading of a time range, and the key
    /// must not move from one day to the next.
    static let rangeKey = "standing"

    /// The domain for one reminder. Built per reminder so the frozen prompt can name its id;
    /// two of them are the same domain (equality is the key).
    static func domain(reminderId: String) -> AskDomain {
        AskDomain(key: domainKey, label: "Reminders", resumesAcrossDays: true) { title, _, _, snapshot in
            ReminderAskPrompt.prompt(reminderId: reminderId, title: title, snapshot: snapshot)
        }
    }

    /// The context Discuss opens for `item`, with its notes (the bridge's, plus any written
    /// here and not yet sent) as the snapshot shows them.
    public static func context(for item: ReminderListItem,
                               notes: [ReminderNote]? = nil,
                               pending: [PendingReminderNote] = []) -> AskContext {
        let title = "Reminder · " + clip(item.text, to: 48)
        return AskContext(
            domain: domain(reminderId: item.id),
            scope: .item,
            area: "reminder",
            timeRange: AskTimeRange(label: "the reminder as it stands now", key: rangeKey),
            title: title,
            subject: "this reminder",
            subjectKey: item.id,
            facts: facts(for: item, notes: notes ?? item.notes, pending: pending),
            related: [item.id],
            suggestedQuestions: [
                "What do I need to do for this?",
                "What's the best time to do it?",
                "Help me break this into steps.",
            ])
    }

    /// The snapshot: the reminder's own fields, then its notes, oldest first.
    static func facts(for item: ReminderListItem, notes: [ReminderNote],
                      pending: [PendingReminderNote]) -> AskFacts {
        let zone = item.timeZone
        var lines = ["Id: \(item.id)", "Text: \(item.text)", "State: \(stateWords(item))"]
        if let fired = item.lastFiredAt {
            lines.append("Last fired: \(ReminderRowText.stamp(fired, zone)) (\(zone.identifier))")
        }
        if let next = item.nextFireUTC {
            let what = item.snoozedUntilUTC == next ? "Snoozed until" : "Next fire"
            lines.append("\(what): \(ReminderRowText.stamp(next, zone)) (\(zone.identifier))")
        }
        if let closed = item.closedAt, item.group == .recent {
            lines.append("Closed: \(ReminderRowText.stamp(closed, zone))")
        }
        if let localTime = item.localTime {
            lines.append("Time of day: \(localTime)")
        }
        lines.append("Repeats: \(item.recurrence?.summary ?? "no, a one-off")")
        if item.firedCount > 0 { lines.append("Times fired: \(item.firedCount)") }

        var noteLines = notes.map { note -> String in
            let who = note.isByUser ? "Owner" : "Jesse"
            let when = note.at.map { ReminderRowText.stamp($0, zone) } ?? "undated"
            return "\(when), \(who): \(note.text)"
        }
        noteLines += pending.map {
            "\(ReminderRowText.stamp($0.at, zone)), Owner (not yet saved): \($0.text)"
        }
        let capped = AskBudget.cap(noteLines, limit: 40, noun: "older notes", totalsCoverAll: false)
        // The newest notes matter most in a long list, so the cap keeps the last ones.
        let kept = noteLines.count > 40 ? Array(noteLines.suffix(40)) : capped.kept
        let notesBlock = AskFacts(heading: "Notes (oldest first)",
                                  lines: kept.isEmpty ? ["none yet"] : kept,
                                  note: capped.note)
        return AskFacts(heading: "Reminder", lines: lines, children: [notesBlock])
    }

    private static func stateWords(_ item: ReminderListItem) -> String {
        switch item.group {
        case .attention: return "fired and waiting for an answer (needs attention)"
        case .upcoming: return "upcoming"
        case .recent:
            switch item.state {
            case "cancelled": return "cancelled"
            case "missed": return "missed"
            default: return "done"
            }
        }
    }

    private static func clip(_ s: String, to n: Int) -> String {
        s.count <= n ? s : String(s.prefix(n - 1)) + "…"
    }
}
