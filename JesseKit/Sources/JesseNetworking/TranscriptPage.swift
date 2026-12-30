import Foundation
import JesseCore
import SwiftData

/// One page from the end of a conversation's history, or, from a bridge that does not page it,
/// the whole of it.
public struct TranscriptPage: Sendable {
    /// How many turns to ask for: the newest page a chat opens on, and each older one after it.
    public static let size = 30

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

extension JesseThread {
    /// Whether a transcript cursor kept for this conversation can be about THIS copy of it. The
    /// cursor says "everything up to here is on the device", but it is kept outside the store. A
    /// conversation taken on from the list into a new store holds none of that, and asking only
    /// for what comes after the cursor would leave it without its history.
    ///
    /// True once it holds a turn the bridge named, or was started here.
    @MainActor
    public var canContinueTranscript: Bool {
        turns.contains { !($0.sourceKey ?? "").isEmpty } || startedHere
    }

    /// Whether this device holds the conversation from its first message: it was typed here, and
    /// the bridge took it on after that. One taken on earlier came from the list, and a message
    /// typed into it before its history loaded does not make it this device's own.
    @MainActor
    public var startedHere: Bool {
        guard let first = orderedTurns.first else { return false }
        return registeredAt.map { first.createdAt <= $0 } ?? true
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
    ///
    /// Returns false, with nothing changed, when it cannot tell what in a whole history is older.
    @MainActor
    public static func insertOlder(_ page: TranscriptPage, into thread: JesseThread,
                                   context: ModelContext,
                                   attach: (HydratedTurn, Turn) -> Void) -> Bool {
        // The turn the missing ones come before.
        let anchor = thread.turns.first { $0.sourceKey == thread.olderHistoryCursor }
            ?? thread.orderedTurns.first { $0.sourceKey != nil }
        var incoming = page.turns
        if !page.isPage {
            guard let older = olderPart(of: incoming, in: thread, before: anchor) else { return false }
            incoming = older
        }
        var limit = anchor?.createdAt ?? thread.orderedTurns.first?.createdAt ?? Date()
        let found = matchFromEnd(incoming, in: thread, olderPage: true)
        for (t, existing) in zip(incoming, found).reversed() {
            if let existing {
                if (existing.sourceKey ?? "").isEmpty, !t.turnKey.isEmpty { existing.sourceKey = t.turnKey }
                limit = min(limit, existing.createdAt)
                continue
            }
            let turn = newTurn(from: t)
            // One without a time is dated now, which is after `limit` too.
            if turn.createdAt >= limit { turn.createdAt = limit.addingTimeInterval(-0.001) }
            limit = turn.createdAt
            attach(t, turn)
            turn.thread = thread
            context.insert(turn)
        }
        // A cursor that did not move would ask for the same page for ever.
        thread.olderHistoryCursor = page.before == thread.olderHistoryCursor ? nil : page.before
        return true
    }

    /// What in a WHOLE history comes before `anchor`: everything up to the first turn that is
    /// here at the anchor or after it. A turn held from further up does not end it, since the
    /// missing ones may be on both sides of that.
    ///
    /// With no such turn (the bridge's files were replaced) only the times can tell. Nil when
    /// they cannot either.
    @MainActor
    private static func olderPart(of whole: [HydratedTurn], in thread: JesseThread,
                                  before anchor: Turn?) -> [HydratedTurn]? {
        guard let anchor else { return whole }
        let here = Set(thread.turns.filter { $0.createdAt >= anchor.createdAt }.compactMap(\.sourceKey))
        if let end = whole.firstIndex(where: { here.contains($0.turnKey) }) { return Array(whole[..<end]) }
        guard whole.allSatisfy({ $0.timestamp != nil }) else { return nil }
        return whole.filter { timestamp($0.timestamp) < anchor.createdAt }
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
