import XCTest
import SwiftData
@testable import Jesse_Mac
import JesseCore
import JesseNetworking

/// The Mac's list asks only for what changed, by the same rules as the phone's.
@MainActor
final class MacChangesOnlySyncTests: XCTestCase {

    private let fake = MacFakeBridgeClient()

    override func setUp() async throws { forget() }
    override func tearDown() async throws { forget() }
    private func forget() {
        UserDefaults.standard.removeObject(forKey: "sessions.etag")
        ConversationSyncStore().setToken(nil, for: nil)
        UnsentFlagStore().conversationIds.forEach(UnsentFlagStore().forget)
    }

    private func coordinator(
        fetch: @escaping @MainActor (ModelContext, FetchDescriptor<JesseThread>) throws -> [JesseThread]
            = { try $0.fetch($1) }) -> MacCoordinator {
        MacCoordinator(configStore: MacTestFixtures.configured(), makeClient: { [fake] _ in fake },
                       sessionDeletionStore: MacTestFixtures.deletionStore(), fetch: fetch)
    }

    private nonisolated static func page(_ ids: [String], deleted: [String] = [], token: String?,
                      changes: Bool = false, more: Bool = false) -> ConversationsPage {
        ConversationsPage(
            conversations: ids.map {
                ConversationSummary(conversationId: $0, sessionId: "s-\($0)", sessionIds: ["s-\($0)"],
                                    lastModified: 1_700_000_000, firstMessage: "hi \($0)")
            },
            deleted: deleted.map { ConversationTombstone(conversationId: $0, deletedMs: 1) },
            etag: "e", total: ids.count, hasMore: more, syncToken: token, isChanges: changes)
    }

    private func ids(_ context: ModelContext) throws -> Set<String> {
        Set(try context.fetch(FetchDescriptor<JesseThread>()).compactMap(\.conversationId))
    }

    func testAfterTheWholeListOnlyChangesAreAskedFor() async throws {
        let context = try MacTestFixtures.context()
        fake.answerPages { since in
            since == nil ? Self.page(["a", "b", "c"], token: "r.3") : Self.page(["d"], deleted: ["c"], token: "r.4", changes: true)
        }
        await coordinator().refreshSessions(context: context)
        await coordinator().refreshSessions(context: context)
        XCTAssertEqual(fake.askedSince, [nil, "r.3"])
        XCTAssertEqual(try ids(context), ["a", "b", "d"], "only the tombstone deleted")
        await coordinator().refreshSessions(context: context)
        XCTAssertEqual(fake.askedSince.last, "r.4")
    }

    func testABridgeThatCannotTellIsReadInFull() async throws {
        let context = try MacTestFixtures.context()
        fake.answerPages { since in
            since == nil ? Self.page(["a"], token: "r.1") : Self.page(["a", "b"], token: nil)
        }
        await coordinator().refreshSessions(context: context)
        await coordinator().refreshSessions(context: context)
        XCTAssertEqual(try ids(context), ["a", "b"])
        await coordinator().refreshSessions(context: context)
        XCTAssertEqual(fake.askedSince, [nil, "r.1", nil], "and by its tag from there on")
    }

    func testAStarThatDidNotGoUpGoesWithTheNextRefresh() async throws {
        let context = try MacTestFixtures.context()
        fake.answerPages { since in 
            Self.page(since == nil ? ["a"] : [], token: "r.1", changes: since != nil)
        }
        let mac = coordinator()
        await mac.refreshSessions(context: context)
        let thread = try XCTUnwrap(context.fetch(FetchDescriptor<JesseThread>()).first)
        thread.setFavorite(true, now: Date(timeIntervalSince1970: 9))
        try context.save()
        fake.flagsFail = true
        mac.pushFavoriteChange(for: thread)
        for _ in 0..<200 { await Task.yield() }

        fake.flagsFail = false
        await coordinator().refreshSessions(context: context)
        XCTAssertEqual(fake.flagPushes.last, FlagPush(conversationId: "a",
                                                      favorite: FlagWrite(value: true, updatedMs: 9_000)))
        let sent = fake.flagPushes.count
        await coordinator().refreshSessions(context: context)
        XCTAssertEqual(fake.flagPushes.count, sent, "once is enough")
    }

    /// The bridge's rate limit is shared by the pages of the list.
    func testAnUnsentStarIsTriedOnceARefreshHoweverManyPagesCome() async throws {
        let context = try MacTestFixtures.context()
        fake.answerPages { since in
            switch since {
            case nil: Self.page(["a"], token: "r.1")
            case "r.1": Self.page(["b"], token: "r.2", changes: true, more: true)
            case "r.2": Self.page(["c"], token: "r.3", changes: true, more: true)
            default: Self.page(["d"], token: "r.4", changes: true)
            }
        }
        let mac = coordinator()
        await mac.refreshSessions(context: context)
        UnsentFlagStore().add(FlagPush(conversationId: "a", favorite: FlagWrite(value: true, updatedMs: 9)))
        fake.flagsFail = true
        await mac.refreshSessions(context: context)
        XCTAssertEqual(try ids(context), ["a", "b", "c", "d"])
        XCTAssertEqual(fake.flagAttempts, 1)
        XCTAssertEqual(UnsentFlagStore().conversationIds, ["a"])
    }

    private struct Unreadable: Error {}

    func testAStoreThatCannotBeReadLosesNothingAndGetsNoSecondCopy() async throws {
        let context = try MacTestFixtures.context()
        fake.answerPages { since in
            since == nil ? Self.page(["a"], token: "r.1") : Self.page(["a"], token: "r.2", changes: true)
        }
        await coordinator().refreshSessions(context: context)
        UnsentFlagStore().add(FlagPush(conversationId: "a", favorite: FlagWrite(value: true, updatedMs: 9)))

        var fails = true
        let mac = coordinator { context, chats in
            if fails { throw Unreadable() }
            return try context.fetch(chats)
        }
        await mac.refreshSessions(context: context)
        XCTAssertEqual(UnsentFlagStore().conversationIds, ["a"])
        fails = false
        await mac.refreshSessions(context: context)
        XCTAssertEqual(fake.askedSince, [nil, "r.1", "r.1"], "the change is asked for again")
        XCTAssertEqual(try context.fetch(FetchDescriptor<JesseThread>()).count, 1)
        XCTAssertEqual(fake.flagPushes.count, 1)
    }

    /// The change is there but cannot be looked up when it is to be sent.
    func testAStarIsNotForgottenWhenItsConversationCannotBeRead() async throws {
        let context = try MacTestFixtures.context()
        fake.answerPages { since in
            Self.page(since == nil ? ["a"] : [], token: "r.1", changes: since != nil)
        }
        var fails = false
        let mac = coordinator { context, chats in
            if fails { throw Unreadable() }
            return try context.fetch(chats)
        }
        await mac.refreshSessions(context: context)
        UnsentFlagStore().add(FlagPush(conversationId: "a", favorite: FlagWrite(value: true, updatedMs: 9)))
        fails = true
        await mac.refreshSessions(context: context)
        XCTAssertEqual(UnsentFlagStore().conversationIds, ["a"])
        fails = false
        await mac.refreshSessions(context: context)
        XCTAssertEqual(fake.flagPushes.count, 1)
    }

    func testARefreshThatFindsNothingReadsNoConversations() async throws {
        let context = try MacTestFixtures.context()
        fake.answerPages { since in
            Self.page(since == nil ? ["a", "b"] : [], deleted: ["z"], token: "r.1", changes: since != nil)
        }
        var reads = 0
        let mac = coordinator { context, chats in
            reads += 1
            return try context.fetch(chats)
        }
        await mac.refreshSessions(context: context)
        let before = reads
        XCTAssertGreaterThan(before, 0)
        await mac.refreshSessions(context: context)
        XCTAssertEqual(fake.askedSince, [nil, "r.1"])
        XCTAssertEqual(reads, before)
    }

    /// The cursor is kept outside the store, and says what an earlier one held.
    func testAConversationInANewStoreLoadsItsHistoryAgain() async throws {
        let context = try MacTestFixtures.context()
        MacCursorStore.setCursor("new-store", "0:900")
        defer { MacCursorStore.clear("new-store") }
        let thread = JesseThread(mode: .ask)
        thread.conversationId = "new-store"
        thread.registeredAt = Date(timeIntervalSince1970: 1)
        context.insert(thread)
        await coordinator().hydrate(thread: thread, context: context)
        XCTAssertEqual(fake.hydrateCalls.map(\.after), [nil])
    }
}
