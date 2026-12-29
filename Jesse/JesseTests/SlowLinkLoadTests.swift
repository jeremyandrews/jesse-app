import XCTest
import SwiftData
@testable import Jesse
import JesseCore
import JesseNetworking

/// The Chats list and a transcript over a link that is slow or fails: what is on screen, what is
/// kept, and what is tried again. Driven through the real `RunCoordinator`, an in-memory store
/// and a fake bridge that serves its list a page at a time.
@MainActor
final class SlowLinkLoadTests: XCTestCase {

    private struct LinkDown: Error {}

    @MainActor
    private final class FakeBridge: JesseClientProtocol {
        var chats: [ConversationSummary] = []
        var deleted: [ConversationTombstone] = []
        var tag = "tag-1"
        var transcripts: [String: [HydratedTurn]] = [:]
        /// Runs before a list page is served; throws to fail it.
        var beforePage: (_ offset: Int) async throws -> Void = { _ in }
        var beforeTranscript: () async throws -> Void = {}
        private(set) var offsets: [Int] = []
        private(set) var unchanged = 0
        private(set) var transcriptCalls = 0

        func firstConversationsPage(etag: String?, limit: Int) async throws -> FirstConversationsPage {
            if etag == tag {
                unchanged += 1
                return .notModified
            }
            let tag = tag
            let page = try await conversationsPage(limit: limit, offset: 0)
            return .page(ConversationsPage(conversations: page.conversations, deleted: page.deleted,
                                           etag: tag, total: page.total, hasMore: page.hasMore))
        }

        func conversationsPage(limit: Int, offset: Int) async throws -> ConversationsPage {
            offsets.append(offset)
            try await beforePage(offset)
            let rows = Array(chats.dropFirst(offset).prefix(limit))
            return ConversationsPage(conversations: rows, deleted: deleted, etag: nil,
                                     total: chats.count, hasMore: offset + rows.count < chats.count)
        }

        func hydrate(conversationId: String, after cursor: String?) async throws
            -> (turns: [HydratedTurn], nextCursor: String) {
            transcriptCalls += 1
            try await beforeTranscript()
            guard let turns = transcripts[conversationId] else { throw JesseError.badResponse(404, "") }
            return (cursor == nil ? turns : [], "end")
        }

        func send(mode: JesseMode, text: String, sessionId: String?,
                  conversationId: String, voice: Bool,
                  instructions: String?, floorOverride: String?,
                  attachments: [JesseAttachment], requestId: UUID,
                  model: String?, effort: String?, sentFor: String?) async throws -> JesseSendResult {
            .running(jobId: "unused", conversationId: nil)
        }
        func result(jobId: String) async throws -> JesseResultState { .running }
        func cancelJob(jobId: String) async throws {}
        func stream(jobId: String) -> AsyncThrowingStream<JesseStreamEvent, Error> {
            AsyncThrowingStream { $0.finish() }
        }
    }

    /// The waits between tries. They pass at once, unless `holds`, when each lasts until it is
    /// cancelled.
    @MainActor
    private final class Waits {
        var holds = false
        private(set) var asked: [TimeInterval] = []
        func sleep(_ seconds: TimeInterval) async {
            asked.append(seconds)
            if holds { try? await Task.sleep(for: .seconds(3600)) }
        }
    }

    private static let etagKey = "jesse.conversations.etag"
    private let bridge = FakeBridge()
    private let waits = Waits()
    private var saveFails = false
    private var context: ModelContext!
    private var coordinator: RunCoordinator!

    override func setUp() async throws {
        UserDefaults.standard.removeObject(forKey: Self.etagKey)
        let container = try ModelContainer(
            for: JesseThread.self, Turn.self, TurnAttachment.self, TurnArtifact.self,
            OutboxItem.self, OutboxAttachment.self,
            configurations: ModelConfiguration(isStoredInMemoryOnly: true))
        context = ModelContext(container)
        context.autosaveEnabled = false
        let suite = UserDefaults(suiteName: "SlowLinkLoadTests.\(UUID().uuidString)")!
        let bridge = bridge, waits = waits
        coordinator = RunCoordinator(
            config: { JesseConfig(host: "studio", port: 8765, token: "tok") },
            makeClient: { _ in bridge },
            save: { [unowned self] context in
                if self.saveFails { throw LinkDown() }
                try context.save()
            },
            loadSleep: { await waits.sleep($0) },
            sessionDeletionStore: PendingSessionDeletionStore(defaults: suite),
            hydrationCursorStore: HydrationCursorStore(defaults: suite))
    }

    override func tearDown() async throws {
        UserDefaults.standard.removeObject(forKey: Self.etagKey)
        coordinator = nil
        context = nil
    }

    // MARK: - The list, a page at a time

    func testTheFirstPageIsThereWhenTheSecondFails() async throws {
        bridge.chats = Self.chats(120)
        bridge.beforePage = { if $0 > 0 { throw LinkDown() } }

        let loaded = await coordinator.refreshSessions(context: context)

        XCTAssertFalse(loaded)
        XCTAssertEqual(try savedIds(), Set((0..<50).map(Self.cid)), "the 50 newest, saved")
        XCTAssertNil(storedTag, "a list that is not all here has no tag")
        XCTAssertEqual(bridge.offsets, [0, 50, 50, 50, 50], "only the failed page is asked for again")
    }

    func testTheRestFollowsWhenTheLinkRecovers() async throws {
        bridge.chats = Self.chats(1_200)
        var failures = 2
        bridge.beforePage = { offset in
            if offset > 0, failures > 0 { failures -= 1; throw LinkDown() }
        }

        let loaded = await coordinator.refreshSessions(context: context)

        XCTAssertTrue(loaded)
        XCTAssertEqual(try savedIds().count, 1_200)
        XCTAssertEqual(storedTag, "tag-1")
        await coordinator.refreshSessions(context: context)
        XCTAssertEqual(bridge.unchanged, 1, "and an unchanged list costs one small call")
    }

    func testASaveThatFailsKeepsTheOldTag() async throws {
        UserDefaults.standard.set("tag-0", forKey: Self.etagKey)
        bridge.chats = Self.chats(3)
        saveFails = true

        let loaded = await coordinator.refreshSessions(context: context)
        XCTAssertFalse(loaded)
        XCTAssertEqual(storedTag, "tag-0")
        XCTAssertTrue(coordinator.chatsLoadFailed)

        saveFails = false
        await coordinator.refreshSessions(context: context)
        XCTAssertEqual(try savedIds().count, 3, "the next load saves what the last one could not")
        XCTAssertEqual(storedTag, "tag-1")
    }

    func testAChatMissingFromThePagesIsNotDeleted() async throws {
        let mine = JesseThread(mode: .ask)
        mine.conversationId = Self.cid(900)
        mine.sessionId = "session"
        let gone = JesseThread(mode: .ask)
        gone.conversationId = Self.cid(901)
        gone.sessionId = "session-2"
        context.insert(mine)
        context.insert(gone)
        try context.save()
        bridge.chats = Self.chats(60)
        bridge.deleted = [ConversationTombstone(conversationId: Self.cid(901), deletedMs: 1)]

        await coordinator.refreshSessions(context: context)

        let ids = try savedIds()
        XCTAssertTrue(ids.contains(Self.cid(900)), "no page names it, and no page deletes it")
        XCTAssertFalse(ids.contains(Self.cid(901)), "a tombstone does")
    }

    func testAChatThatMovesBetweenPagesIsNotLost() async throws {
        bridge.chats = Self.chats(120)
        var moved = false
        bridge.beforePage = { [bridge] offset in
            guard offset > 0, !moved else { return }
            moved = true
            // A reply lifts the oldest chat to the top, which has already been read.
            bridge.chats.insert(bridge.chats.removeLast(), at: 0)
        }

        await coordinator.refreshSessions(context: context)

        XCTAssertEqual(try savedIds(), Set((0..<120).map(Self.cid)))
        XCTAssertEqual(try context.fetchCount(FetchDescriptor<JesseThread>()), 120, "and none twice")
    }

    func testOverlappingRefreshesBothSeeTheResult() async throws {
        bridge.chats = Self.chats(1)
        let gate = Gate()
        bridge.beforePage = { _ in await gate.wait() }
        let context = context!, coordinator = coordinator!

        let first = Task { await coordinator.refreshSessions(context: context) }
        await until("the first refresh is out") { self.bridge.offsets.count == 1 }
        let second = Task {
            let loaded = await coordinator.refreshSessions(context: context)
            return (loaded, (try? context.fetchCount(FetchDescriptor<JesseThread>())) ?? -1)
        }
        // Let the second call run as far as it can before the answer comes.
        for _ in 0..<20 { await Task.yield() }
        gate.open()

        let one = await first.value, two = await second.value
        XCTAssertTrue(one)
        XCTAssertTrue(two.0)
        XCTAssertEqual(two.1, 1, "the second caller returns to a list that has the chat")
        XCTAssertEqual(bridge.offsets, [0], "one load served both")
    }

    // MARK: - Failure, said and retried

    func testAFailedLoadIsShownAndASuccessClearsIt() async throws {
        bridge.beforePage = { _ in throw LinkDown() }
        await coordinator.refreshSessions(context: context)
        XCTAssertEqual(waits.asked, [2, 5, 15])
        XCTAssertTrue(coordinator.chatsLoadFailed)
        XCTAssertEqual(ThreadListView.loadFailedText, "Could not load new chats. Pull to try again.")

        bridge.beforePage = { _ in }
        await coordinator.refreshSessions(context: context)
        XCTAssertFalse(coordinator.chatsLoadFailed)
    }

    func testNothingIsShownWhileItIsStillTrying() async throws {
        waits.holds = true
        bridge.beforePage = { _ in throw LinkDown() }
        let context = context!, coordinator = coordinator!
        let load = Task { await coordinator.refreshSessions(context: context) }
        await until("the first wait") { self.waits.asked == [2] }
        XCTAssertFalse(coordinator.chatsLoadFailed)
        XCTAssertTrue(coordinator.isLoadingChats)

        // A pull, a new foreground or a recovered network ends the wait and starts over.
        bridge.beforePage = { _ in }
        coordinator.reloadAfterInterruption(context: context)
        let loaded = await load.value
        XCTAssertTrue(loaded)
        XCTAssertFalse(coordinator.isLoadingChats)
    }

    func testAnEmptyChatThatDidNotLoadOffersTryAgain() async throws {
        let chat = try adoptedChat()
        bridge.transcripts[Self.cid(1)] = [Self.turn("user", "hi", "s:0"), Self.turn("assistant", "hello", "s:1")]
        bridge.beforeTranscript = { throw LinkDown() }

        await coordinator.hydrateOnOpen(thread: chat, context: context)
        XCTAssertEqual(waits.asked, [2, 5, 15])
        XCTAssertEqual(notice(chat), .failedEmpty)
        XCTAssertEqual(TranscriptNotice.failedText, "Could not load this chat")
        XCTAssertEqual(TranscriptNotice.retryText, "Try again")

        bridge.beforeTranscript = {}
        await coordinator.hydrateOnOpen(thread: chat, context: context)
        XCTAssertNil(notice(chat))
        XCTAssertEqual(chat.orderedTurns.map(\.text), ["hi", "hello"])
    }

    func testAChatWithMessagesKeepsThemAndSaysSoInOneLine() async throws {
        let chat = try adoptedChat()
        let turn = Turn(role: .user, text: "already here")
        turn.thread = chat
        context.insert(turn)
        try context.save()
        bridge.beforeTranscript = { throw LinkDown() }

        await coordinator.hydrateOnOpen(thread: chat, context: context)

        XCTAssertEqual(notice(chat), .failedLine)
        XCTAssertEqual(chat.orderedTurns.map(\.text), ["already here"])
    }

    func testANewChatTheBridgeNeverHeardOfSaysNothing() async throws {
        let chat = JesseThread(mode: .ask)
        context.insert(chat)
        bridge.beforeTranscript = { throw LinkDown() }
        await coordinator.hydrateOnOpen(thread: chat, context: context)
        XCTAssertNil(notice(chat))
        XCTAssertEqual(waits.asked, [])
    }

    func testATranscriptThatCannotBeSavedIsReadAgain() async throws {
        let chat = try adoptedChat()
        bridge.transcripts[Self.cid(1)] = [Self.turn("user", "hi", "s:0")]
        saveFails = true
        await coordinator.hydrateOnOpen(thread: chat, context: context)
        XCTAssertEqual(coordinator.transcriptLoadStates[chat.id], .failed)

        saveFails = false
        await coordinator.hydrateOnOpen(thread: chat, context: context)
        XCTAssertNil(coordinator.transcriptLoadStates[chat.id])
        XCTAssertFalse(context.hasChanges)
        XCTAssertEqual(chat.orderedTurns.map(\.text), ["hi"], "once, not twice")
    }

    // MARK: - A tapped notification

    func testATapOpensAnUnknownChatWhenTheListFails() async throws {
        bridge.beforePage = { _ in throw LinkDown() }
        bridge.transcripts[Self.cid(7)] = [Self.turn("user", "Morning routine", "s:0"),
                                           Self.turn("assistant", "Done.", "s:1")]
        let tap = PushTap(jobId: "job", conversationId: Self.cid(7).uppercased())

        let opened = await coordinator.thread(forTap: tap, liveThreadID: nil, context: context)

        let chat = try XCTUnwrap(opened)
        XCTAssertEqual(chat.conversationId, Self.cid(7))
        XCTAssertEqual(chat.orderedTurns.map(\.text), ["Morning routine", "Done."])
        XCTAssertEqual(bridge.offsets, [], "and without asking for the list")

        // The list, when it does load, finds the chat already here.
        bridge.beforePage = { _ in }
        bridge.chats = [Self.chat(7, title: "Morning routine report")]
        await coordinator.refreshSessions(context: context)
        XCTAssertEqual(try context.fetchCount(FetchDescriptor<JesseThread>()), 1)
        XCTAssertEqual(chat.aiTitle, "Morning routine report")
    }

    func testATapOpensTheChatEvenWhenItsTranscriptFails() async throws {
        bridge.beforeTranscript = { throw LinkDown() }
        let tap = PushTap(jobId: nil, conversationId: Self.cid(7))
        let opened = await coordinator.thread(forTap: tap, liveThreadID: nil, context: context)
        let chat = try XCTUnwrap(opened)
        await coordinator.hydrateOnOpen(thread: chat, context: context)
        XCTAssertEqual(notice(chat), .failedEmpty, "it opens on Try again, not on an empty chat")
    }

    func testATapOnAChatTheBridgeDoesNotKnowLandsOnTheList() async throws {
        let tap = PushTap(jobId: nil, conversationId: Self.cid(7))
        let opened = await coordinator.thread(forTap: tap, liveThreadID: nil, context: context)
        XCTAssertNil(opened)
        XCTAssertEqual(try context.fetchCount(FetchDescriptor<JesseThread>()), 0, "no stub is left behind")
    }

    // MARK: - What the empty-chat cleanup may take

    func testAnAdoptedChatWithNoSessionYetIsNotReaped() async throws {
        bridge.chats = [Self.chat(1)]
        await coordinator.refreshSessions(context: context)
        XCTAssertEqual(try context.fetch(EmptyConversations.candidates()).count, 0)
    }

    // MARK: - Fixtures

    private static func cid(_ n: Int) -> String {
        String(format: "%08x-2222-4333-8444-555555555555", n)
    }

    private static func chat(_ n: Int, title: String? = nil) -> ConversationSummary {
        ConversationSummary(conversationId: cid(n), lastModified: 1_700_000_000 - UInt64(n),
                            firstMessage: "Question \(n)", title: title,
                            registeredMs: 1_700_000_000_000)
    }

    private static func chats(_ count: Int) -> [ConversationSummary] { (0..<count).map { chat($0) } }

    private static func turn(_ role: String, _ text: String, _ key: String) -> HydratedTurn {
        HydratedTurn(role: role, text: text, timestamp: nil, turnKey: key)
    }

    private var storedTag: String? { UserDefaults.standard.string(forKey: Self.etagKey) }

    /// What a second context reads, which is only what was saved.
    private func savedIds() throws -> Set<String> {
        let saved = ModelContext(context.container)
        return Set(try saved.fetch(FetchDescriptor<JesseThread>()).compactMap(\.conversationId))
    }

    private func adoptedChat() throws -> JesseThread {
        let chat = JesseThread(mode: .ask)
        chat.conversationId = Self.cid(1)
        chat.registeredAt = Date()
        context.insert(chat)
        try context.save()
        return chat
    }

    private func notice(_ chat: JesseThread) -> TranscriptNotice? {
        .decide(coordinator.transcriptLoadStates[chat.id], isEmpty: chat.turns.isEmpty, running: false)
    }

    private func until(_ what: String, _ condition: () -> Bool) async {
        let deadline = Date().addingTimeInterval(30)
        while !condition() {
            if Date() > deadline { return XCTFail("timed out waiting: \(what)") }
            try? await Task.sleep(for: .milliseconds(5))
        }
    }

    @MainActor
    private final class Gate {
        private var isOpen = false
        private var waiting: [CheckedContinuation<Void, Never>] = []
        func wait() async {
            if !isOpen { await withCheckedContinuation { waiting.append($0) } }
        }
        func open() {
            isOpen = true
            waiting.forEach { $0.resume() }
            waiting = []
        }
    }
}
