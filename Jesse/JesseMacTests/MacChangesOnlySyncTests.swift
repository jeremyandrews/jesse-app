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

    private func coordinator() -> MacCoordinator {
        MacCoordinator(configStore: MacTestFixtures.configured(), makeClient: { [fake] _ in fake },
                       sessionDeletionStore: MacTestFixtures.deletionStore())
    }

    private nonisolated static func page(_ ids: [String], deleted: [String] = [], token: String?,
                      changes: Bool = false) -> ConversationsPage {
        ConversationsPage(
            conversations: ids.map {
                ConversationSummary(conversationId: $0, sessionId: "s-\($0)", sessionIds: ["s-\($0)"],
                                    lastModified: 1_700_000_000, firstMessage: "hi \($0)")
            },
            deleted: deleted.map { ConversationTombstone(conversationId: $0, deletedMs: 1) },
            etag: "e", total: ids.count, hasMore: false, syncToken: token, isChanges: changes)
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
}
