import Foundation
import JesseCore
import SwiftData

/// One page from the end of a conversation's history, or, from a bridge that does not page it,
/// the whole of it.
public struct TranscriptPage: Sendable {
    /// The newest page a chat opens on, and each older page after it.
    public static let turns = 30

    public let turns: [HydratedTurn]
    /// The cursor for what comes AFTER the conversation's true end, on every page.
    public let nextCursor: String
    /// Where the next older page continues; nil when nothing is older.
    public let before: String?
    /// False when the answer is the whole history.
    public let isPage: Bool

    public init(turns: [HydratedTurn], nextCursor: String, before: String?, isPage: Bool) {
        self.turns = turns
        self.nextCursor = nextCursor
        self.before = before
        self.isPage = isPage
    }
}

extension TranscriptMerge {
    /// How far the phone's clock and the bridge's may differ when a turn is matched by time.
    static let clockSlack: TimeInterval = 120

    /// Match a page against the turns that have no key yet, NEWEST first. `plan` goes oldest
    /// first, which is right when the whole history comes in and wrong for its end: the page's
    /// "ok" would take the key of the first "ok" ever said here.
    ///
    /// Two things keep a turn from the wrong bubble. A message is written down by the bridge
    /// after it was typed here, and a reply before it was shown here, so a match that runs the
    /// other way in time is another message with the same words. And for an
    /// `olderPage` a turn newer than the newest keyed one is not looked at: it was only just
    /// said.
    ///
    /// Returns, for each incoming turn, the existing turn it is, or nil when it is new.
    @MainActor
    static func matchFromEnd(_ incoming: [HydratedTurn], in thread: JesseThread,
                             olderPage: Bool) -> [Turn?] {
        let existing = thread.orderedTurns
        var byKey: [String: Turn] = [:]
        for turn in existing {
            if let key = turn.sourceKey, !key.isEmpty { byKey[key] = turn }
        }
        let newestKeyed = existing.last { !($0.sourceKey ?? "").isEmpty }?.createdAt
        var unkeyed: [String: [Turn]] = [:]
        for turn in existing where (turn.sourceKey ?? "").isEmpty {
            if olderPage, let newestKeyed, turn.createdAt > newestKeyed { continue }
            unkeyed[matchKey(role: turn.role, text: turn.text), default: []].append(turn)
        }
        var found: [Turn?] = Array(repeating: nil, count: incoming.count)
        for (i, t) in incoming.enumerated().reversed() {
            if !t.turnKey.isEmpty, let held = byKey[t.turnKey] {
                found[i] = held
                continue
            }
            let identity = matchKey(role: t.role, text: t.text)
            let written = t.timestamp.map { timestamp($0) }
            guard let at = unkeyed[identity]?.lastIndex(where: { turn in
                guard let written else { return true }
                let later = written.timeIntervalSince(turn.createdAt)
                return turn.isUser ? later >= -clockSlack : later <= clockSlack
            }) else { continue }
            found[i] = unkeyed[identity]?.remove(at: at)
        }
        return found
    }

    /// Put a page of OLDER turns into `thread`, before everything they come before, and note
    /// where the next one continues. Inserts nothing the thread already holds.
    ///
    /// Older history is not news: neither the reply stamp behind the unread dot nor the
    /// conversation's last activity moves.
    ///
    /// Each turn keeps its own time unless that would put it after the turn it precedes, or it
    /// has none; then it goes one millisecond ahead of that turn.
    @MainActor
    public static func insertOlder(_ page: TranscriptPage, into thread: JesseThread,
                                   context: ModelContext,
                                   attach: (HydratedTurn, Turn) -> Void) {
        let held = Set(thread.turns.compactMap(\.sourceKey))
        var incoming = page.turns
        if !page.isPage {
            // The whole history: only what comes before the oldest turn already here is older.
            incoming = Array(incoming.prefix { !held.contains($0.turnKey) })
            if incoming.count == page.turns.count { incoming = [] }
        }
        let anchor = thread.turns.first { $0.sourceKey == thread.olderHistoryCursor }
            ?? thread.orderedTurns.first { $0.sourceKey != nil }
        var limit = anchor?.createdAt ?? thread.orderedTurns.first?.createdAt ?? Date()
        let found = matchFromEnd(incoming, in: thread, olderPage: true)
        for (t, existing) in zip(incoming, found).reversed() {
            if let existing {
                if (existing.sourceKey ?? "").isEmpty, !t.turnKey.isEmpty { existing.sourceKey = t.turnKey }
                limit = min(limit, existing.createdAt)
                continue
            }
            let turn = newTurn(from: t)
            let written = timestamp(t.timestamp, fallback: .distantFuture)
            turn.createdAt = written < limit ? written : limit.addingTimeInterval(-0.001)
            limit = turn.createdAt
            attach(t, turn)
            turn.thread = thread
            context.insert(turn)
        }
        // A cursor that did not move would ask for the same page for ever.
        thread.olderHistoryCursor = page.before == thread.olderHistoryCursor ? nil : page.before
    }

    /// The same as `plan`, for the newest page of a conversation, as actions on
    /// `thread.orderedTurns`.
    @MainActor
    public static func planNewestPage(_ incoming: [HydratedTurn],
                                      into thread: JesseThread) -> [TranscriptMergeAction] {
        let index = Dictionary(uniqueKeysWithValues:
            thread.orderedTurns.enumerated().map { (ObjectIdentifier($0.element), $0.offset) })
        return zip(incoming, matchFromEnd(incoming, in: thread, olderPage: false)).map { t, turn in
            guard let turn, let i = index[ObjectIdentifier(turn)] else { return .insert }
            return !t.turnKey.isEmpty && turn.sourceKey == t.turnKey ? .skip : .bind(existingIndex: i)
        }
    }
}
