import Foundation
import JesseCore

/// The stars, archives and read marks made here that the bridge has not confirmed yet.
///
/// A push that failed used to repair itself: the next full list showed the bridge behind, and the
/// change went up again. A list of only what CHANGED never shows a chat whose push failed, since
/// on the bridge nothing happened to it. So the change is remembered here before it is sent, and
/// each refresh sends what is left.
///
/// Only which flag and its clock are kept. The value is read from the conversation when it is
/// sent, so what goes up is always the latest.
public struct UnsentFlagStore {
    private static let key = "jesse.conversations.unsentFlags"
    private let defaults: UserDefaults

    public init(defaults: UserDefaults = .standard) { self.defaults = defaults }

    /// Conversation id to flag name to the clock of the change.
    private var all: [String: [String: Int]] {
        get { defaults.dictionary(forKey: Self.key) as? [String: [String: Int]] ?? [:] }
        nonmutating set {
            if newValue.isEmpty { defaults.removeObject(forKey: Self.key) }
            else { defaults.set(newValue, forKey: Self.key) }
        }
    }

    public var conversationIds: [String] { all.keys.sorted() }

    /// Remember a change, before it is sent.
    public func add(_ push: FlagPush) {
        var all = all
        for (flag, ms) in Self.clocks(push) {
            all[push.conversationId, default: [:]][flag] = max(ms, all[push.conversationId]?[flag] ?? 0)
        }
        self.all = all
    }

    /// The bridge has this change. A later one to the same flag stays.
    public func confirm(_ push: FlagPush) {
        var all = all
        for (flag, ms) in Self.clocks(push) where (all[push.conversationId]?[flag] ?? .max) <= ms {
            all[push.conversationId]?[flag] = nil
        }
        if all[push.conversationId]?.isEmpty == true { all[push.conversationId] = nil }
        self.all = all
    }

    /// There is nothing to send for this conversation any more.
    public func forget(_ conversationId: String) {
        var all = all
        all[conversationId] = nil
        self.all = all
    }

    /// What to send for `thread` now, or nil.
    @MainActor
    public func push(for thread: JesseThread) -> FlagPush? {
        guard let cid = thread.conversationId, let flags = all[cid] else { return nil }
        return FlagPush(
            conversationId: cid,
            favorite: flags["favorite"].map { _ in
                FlagWrite(value: thread.isFavorite, updatedMs: thread.favoriteUpdatedMs) },
            archived: flags["archived"].map { _ in
                FlagWrite(value: thread.isArchived, updatedMs: thread.archivedUpdatedMs) },
            read: flags["read"].map { _ in
                ReadWrite(throughMs: thread.readThroughMs, updatedMs: thread.readUpdatedMs) })
    }

    /// Send one change and settle it. A failure keeps it for the next refresh, except that a
    /// bridge which refuses it, or does not know the conversation, would only do so again.
    @MainActor
    public func send(_ push: FlagPush, to client: any FlagSyncing) async {
        do {
            try await push.send(to: client)
            confirm(push)
        } catch JesseError.badResponse(let code, _) where code == 400 || code == 404 {
            confirm(push)
        } catch {}
    }

    private static func clocks(_ push: FlagPush) -> [(String, Int)] {
        [push.favorite.map { ("favorite", $0.updatedMs) },
         push.archived.map { ("archived", $0.updatedMs) },
         push.read.map { ("read", $0.updatedMs) }].compactMap { $0 }
    }
}
