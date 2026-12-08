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
        // The title is the reminder's own words, so it stays out of the instructions: the
        // prompt names the reminder by its id and quotes its words only inside the fence.
        AskDomain(key: domainKey, label: "Reminders", resumesAcrossDays: true) { _, _, _, snapshot in
            ReminderAskPrompt.prompt(reminderId: reminderId, snapshot: snapshot)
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
        var lines = ["Id: \(item.id)", "Text: \(quoted(item.text))", "State: \(stateWords(item))"]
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
            return "\(when), \(who): \(quoted(note.text))"
        }
        noteLines += pending.map {
            "\(ReminderRowText.stamp($0.at, zone)), Owner (not yet saved): \(quoted($0.text))"
        }
        let kept = newestWithinBudget(noteLines)
        let left = noteLines.count - kept.count
        let notesBlock = AskFacts(heading: "Notes (oldest first)",
                                  lines: kept.isEmpty ? ["none yet"] : kept,
                                  note: left > 0 ? "\(left) older \(left == 1 ? "note" : "notes") left out" : nil)
        return AskFacts(heading: "Reminder", lines: lines, children: [notesBlock])
    }

    /// How many notes the snapshot carries at most, and how many characters of them. The
    /// characters keep the whole snapshot under `AskBudget.maxCharacters`, whose clamp keeps
    /// the START of a block: a long list cut there would lose its newest notes, which are the
    /// ones a discussion is most likely about. So the notes are chosen here, newest first.
    static let maxNotes = 40
    static let maxNoteCharacters = 9_000

    /// The newest of `lines` (given oldest first) that fit `maxNotes` and
    /// `maxNoteCharacters`, returned oldest first. The newest one is always kept.
    static func newestWithinBudget(_ lines: [String]) -> [String] {
        var kept: [String] = []
        var used = 0
        for line in lines.reversed() {
            let cost = line.count + 8
            if !kept.isEmpty && (kept.count >= maxNotes || used + cost > maxNoteCharacters) { break }
            kept.append(line)
            used += cost
        }
        return kept.reversed()
    }

    /// Words the owner or an earlier conversation wrote, made safe to quote inside the fence:
    /// one line (a line break shown as ⏎, so a note cannot start a line of its own), and no
    /// run of three dashes, so nothing quoted can read as the fence that closes it.
    static func quoted(_ text: String) -> String {
        var out = text
            .replacingOccurrences(of: "\r\n", with: "\n")
            .replacingOccurrences(of: "\r", with: "\n")
            .replacingOccurrences(of: "\n", with: " ⏎ ")
        out = out.replacingOccurrences(of: "-{3,}", with: "—", options: .regularExpression)
        return out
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
