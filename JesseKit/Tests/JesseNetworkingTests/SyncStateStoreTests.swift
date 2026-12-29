import JesseCore
import SwiftData
import XCTest
@testable import JesseNetworking

/// What a device remembers between two refreshes: how far it has the list, in which store, and
/// which of its own changes the bridge has not confirmed.
@MainActor
final class SyncStateStoreTests: XCTestCase {

    private var defaults: UserDefaults!

    override func setUp() async throws {
        defaults = UserDefaults(suiteName: "SyncStateStoreTests.\(UUID().uuidString)")!
    }

    // MARK: - The token

    func testATokenIsOnlyForTheStoreItWasSavedWith() {
        let sync = ConversationSyncStore(defaults: defaults)
        XCTAssertFalse(sync.isForeign(to: "one"), "nothing is remembered yet")
        sync.setToken("a.1", for: "one")
        XCTAssertEqual(ConversationSyncStore(defaults: defaults).token(for: "one"), "a.1")
        XCTAssertNil(sync.token(for: "two"))
        XCTAssertTrue(sync.isForeign(to: "two"))
        XCTAssertNil(sync.token(for: nil), "a store that cannot be told apart")
        sync.setToken("a.2", for: nil)
        XCTAssertNil(sync.token(for: "one"))
    }

    func testAStoreFileKeepsItsIdentityAndAnotherHasItsOwn() throws {
        let dir = FileManager.default.temporaryDirectory
            .appendingPathComponent("SyncStateStoreTests-\(UUID().uuidString)", isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        defer { try? FileManager.default.removeItem(at: dir) }
        func open(_ name: String) throws -> ModelContainer {
            try ModelContainer(for: jesseCurrentSchema, configurations: ModelConfiguration(
                schema: jesseCurrentSchema, url: dir.appendingPathComponent(name)))
        }
        let first = try XCTUnwrap(LocalStoreIdentity.of(open("a.store")))
        XCTAssertEqual(LocalStoreIdentity.of(try open("a.store")), first, "the next launch")
        XCTAssertNotEqual(LocalStoreIdentity.of(try open("b.store")), first)
        func memory() throws -> ModelContainer {
            try ModelContainer(for: jesseCurrentSchema, configurations: ModelConfiguration(
                schema: jesseCurrentSchema, isStoredInMemoryOnly: true))
        }
        let one = try memory(), two = try memory()
        XCTAssertEqual(LocalStoreIdentity.of(one), LocalStoreIdentity.of(one))
        XCTAssertNotEqual(LocalStoreIdentity.of(one), LocalStoreIdentity.of(two))
    }

    // MARK: - Changes the bridge has not confirmed

    private actor Bridge: FlagSyncing {
        var error: JesseError?
        private(set) var got: [FlagPush] = []
        func fail(_ error: JesseError?) { self.error = error }
        func setFlags(conversationId: String, favorite: FlagWrite?, archived: FlagWrite?,
                      read: ReadWrite?) async throws {
            if let error { throw error }
            got.append(FlagPush(conversationId: conversationId, favorite: favorite, archived: archived,
                                read: read))
        }
    }

    private func star(_ ms: Int) -> FlagPush {
        FlagPush(conversationId: "c", favorite: FlagWrite(value: true, updatedMs: ms))
    }

    func testAChangeStaysUntilTheBridgeHasIt() async {
        let unsent = UnsentFlagStore(defaults: defaults), bridge = Bridge()
        unsent.add(star(5))
        await bridge.fail(.connectionLost)
        await unsent.send(star(5), to: bridge)
        XCTAssertEqual(UnsentFlagStore(defaults: defaults).conversationIds, ["c"], "and past a quit")
        await bridge.fail(nil)
        await unsent.send(star(5), to: bridge)
        XCTAssertEqual(unsent.conversationIds, [])
    }

    func testOneFlagsAnswerDoesNotSettleAnotherNorALaterChange() {
        let unsent = UnsentFlagStore(defaults: defaults)
        unsent.add(star(5))
        unsent.add(FlagPush(conversationId: "c", archived: FlagWrite(value: true, updatedMs: 6)))
        unsent.confirm(FlagPush(conversationId: "c", archived: FlagWrite(value: true, updatedMs: 6)))
        XCTAssertEqual(unsent.conversationIds, ["c"], "the star is still waiting")
        unsent.add(star(9))
        unsent.confirm(star(5))
        XCTAssertEqual(unsent.conversationIds, ["c"], "and so is what was changed after it was sent")
        unsent.confirm(star(9))
        XCTAssertEqual(unsent.conversationIds, [])
    }

    func testWhatGoesUpIsTheConversationAsItIsNow() throws {
        let unsent = UnsentFlagStore(defaults: defaults)
        let thread = JesseThread(mode: .ask)
        thread.conversationId = "c"
        XCTAssertNil(unsent.push(for: thread))
        unsent.add(star(5))
        thread.setFavorite(false, now: Date(timeIntervalSince1970: 9))
        XCTAssertEqual(unsent.push(for: thread),
                       FlagPush(conversationId: "c", favorite: FlagWrite(value: false, updatedMs: 9_000)))
    }

    /// The conversation is not known there (yet). When it is, the list names it as changed.
    func testAChangeTheBridgeRefusesIsNotSentForEver() async {
        let unsent = UnsentFlagStore(defaults: defaults), bridge = Bridge()
        unsent.add(star(5))
        await bridge.fail(.badResponse(404, ""))
        await unsent.send(star(5), to: bridge)
        XCTAssertEqual(unsent.conversationIds, [])
    }
}
