import XCTest
import SwiftData
import SwiftUI
@testable import Jesse
import JesseCore
import JesseNetworking

/// What the phone downloads once it is up to date: only the chats that changed, and the newest
/// page of a chat before the rest of it. Driven through the real `RunCoordinator`, an in-memory
/// store, and a fake bridge that counts changes and cuts pages the way the real one does.
@MainActor
final class ChangesOnlySyncTests: XCTestCase {

    private struct LinkDown: Error {}

    @MainActor
    private final class FakeBridge: JesseClientProtocol {
        enum Age { case current, beforeTokens }
        var age = Age.current

        // MARK: The list
        private var rows: [ConversationSummary] = []
        private var changedAt: [String: Int] = [:]
        private var change = 0
        var deleted: [ConversationTombstone] = []
        /// New whenever the bridge has lost its record of changes.
        var record = "a"
        var beforeList: () async throws -> Void = {}
        /// Every list call, as the app asked it.
        private(set) var listCalls: [String] = []
        /// How many chats each list answer carried.
        private(set) var sent: [Int] = []

        func put(_ row: ConversationSummary) {
            rows.removeAll { $0.conversationId == row.conversationId }
            rows.insert(row, at: 0)
            change += 1
            changedAt[row.conversationId] = change
        }
        func delete(_ id: String) {
            rows.removeAll { $0.conversationId == id }
            deleted.append(ConversationTombstone(conversationId: id, deletedMs: 1))
        }
        /// Off the list with no tombstone, which must delete nothing.
        func hide(_ id: String) { rows.removeAll { $0.conversationId == id } }

        private var token: String { "\(record).\(change)" }
        var tag: String { "\(record)-\(change)-\(rows.count)-\(deleted.count)" }

        func firstConversationsPage(etag: String?, limit: Int) async throws -> FirstConversationsPage {
            listCalls.append("tag \(etag ?? "none")")
            if etag == tag { return .notModified }
            let tag = tag
            let page = try await conversationsPage(limit: limit, offset: 0)
            return .page(ConversationsPage(conversations: page.conversations, deleted: page.deleted,
                                           etag: tag, total: page.total, hasMore: page.hasMore,
                                           syncToken: page.syncToken))
        }

        func conversationsPage(limit: Int, offset: Int) async throws -> ConversationsPage {
            listCalls.append("page \(offset)")
            let token = age == .current && offset == 0 ? token : nil
            try await beforeList()
            let cut = Array(rows.dropFirst(offset).prefix(limit))
            sent.append(cut.count)
            return ConversationsPage(conversations: cut, deleted: deleted, etag: nil, total: rows.count,
                                     hasMore: offset + cut.count < rows.count, syncToken: token)
        }

        func conversationChanges(since sentToken: String, limit: Int) async throws -> ConversationsPage {
            listCalls.append("since \(sentToken)")
            let parts = sentToken.split(separator: ".")
            guard age == .current, parts.first.map(String.init) == record,
                  let since = parts.last.flatMap({ Int($0) }) else {
                return try await conversationsPage(limit: limit, offset: 0)
            }
            try await beforeList()
            let all = rows.filter { changedAt[$0.conversationId]! > since }
                .sorted { changedAt[$0.conversationId]! < changedAt[$1.conversationId]! }
            let cut = Array(all.prefix(limit))
            sent.append(cut.count)
            let more = cut.count < all.count
            let reached = more ? changedAt[cut.last!.conversationId]! : change
            return ConversationsPage(conversations: cut, deleted: deleted, etag: nil, total: all.count,
                                     hasMore: more, syncToken: "\(record).\(reached)", isChanges: true)
        }

        // MARK: Transcripts
        var transcripts: [String: [HydratedTurn]] = [:]
        /// Runs before a transcript answer is cut; `before` is nil for the newest page.
        var beforePage: (_ before: String?) async throws -> Void = { _ in }
        var beforeDelta: () async throws -> Void = {}
        /// Every transcript call, as the app asked it.
        private(set) var turnCalls: [String] = []

        func hydrate(conversationId: String, after cursor: String?) async throws
            -> (turns: [HydratedTurn], nextCursor: String) {
            turnCalls.append("after \(cursor ?? "start")")
            try await beforeDelta()
            guard let turns = transcripts[conversationId] else { throw JesseError.badResponse(404, "") }
            return (Array(turns.dropFirst(cursor.flatMap(Int.init) ?? 0)), String(turns.count))
        }

        func hydratePage(conversationId: String, last: Int, before cursor: String?) async throws
            -> TranscriptPage {
            turnCalls.append("last \(last) before \(cursor ?? "end")")
            try await beforePage(cursor)
            guard var turns = transcripts[conversationId] else { throw JesseError.badResponse(404, "") }
            let next = String(turns.count)
            if age == .beforeTokens {
                return TranscriptPage(turns: turns, nextCursor: next, before: nil, isPage: false)
            }
            if let cursor {
                guard let end = turns.firstIndex(where: { $0.turnKey == cursor }) else {
                    throw JesseError.badResponse(400, "before is not a cursor of this conversation")
                }
                turns = Array(turns[..<end])
            }
            let page = Array(turns.suffix(last))
            return TranscriptPage(turns: page, nextCursor: next,
                                  before: page.count < turns.count ? page.first?.turnKey : nil,
                                  isPage: true)
        }

        // MARK: Flags and sending
        var flagsFail = false
        private(set) var flagPushes: [FlagPush] = []
        nonisolated func setFlags(conversationId: String, favorite: FlagWrite?, archived: FlagWrite?,
                                  read: ReadWrite?) async throws {
            try await took(FlagPush(conversationId: conversationId, favorite: favorite,
                                    archived: archived, read: read))
        }
        private func took(_ push: FlagPush) throws {
            if flagsFail { throw LinkDown() }
            flagPushes.append(push)
        }

        var reply = ""
        private(set) var titles = 0
        func title(forDigest digest: String, conversationId: String?) async -> String? {
            titles += 1
            return nil
        }
        func send(mode: JesseMode, text: String, sessionId: String?,
                  conversationId: String, voice: Bool,
                  instructions: String?, floorOverride: String?,
                  attachments: [JesseAttachment], requestId: UUID,
                  model: String?, effort: String?, sentFor: String?) async throws -> JesseSendResult {
            // The bridge writes the message and the reply down before it hands the reply over.
            let n = transcripts[conversationId]?.count ?? 0
            transcripts[conversationId, default: []] += [
                ChangesOnlySyncTests.turn("user", text, n, at: Date()),
                ChangesOnlySyncTests.turn("assistant", reply, n + 1, at: Date()),
            ]
            return .running(jobId: "job-\(n)", conversationId: conversationId)
        }
        func result(jobId: String) async throws -> JesseResultState {
            .done(JesseReply(text: reply, sessionId: "s"))
        }
        func cancelJob(jobId: String) async throws {}
        func stream(jobId: String) -> AsyncThrowingStream<JesseStreamEvent, Error> {
            AsyncThrowingStream { $0.finish() }
        }
    }

    /// The waits between tries and between background pages. They pass at once, unless `holds`.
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
    private var bridge: FakeBridge!
    private var waits: Waits!
    private var saveFails = false
    private var fetchFails = false
    private var frugal = true
    private var context: ModelContext!
    private var suite: UserDefaults!
    private var coordinator: RunCoordinator!

    override func setUp() async throws {
        UserDefaults.standard.removeObject(forKey: Self.etagKey)
        bridge = FakeBridge()
        waits = Waits()
        context = try Self.emptyStore()
        suite = UserDefaults(suiteName: "ChangesOnlySyncTests.\(UUID().uuidString)")!
        coordinator = makeCoordinator()
    }

    private static func emptyStore() throws -> ModelContext {
        let context = ModelContext(try ModelContainer(
            for: jesseCurrentSchema,
            configurations: ModelConfiguration(schema: jesseCurrentSchema, isStoredInMemoryOnly: true)))
        context.autosaveEnabled = false
        return context
    }

    /// The app, from what it keeps on the device.
    private func makeCoordinator() -> RunCoordinator {
        let bridge = bridge!, waits = waits!
        return RunCoordinator(
            config: { JesseConfig(host: "studio", port: 8765, token: "tok") },
            makeClient: { _ in bridge },
            speak: { _ in },
            save: { [unowned self] context in
                if self.saveFails { throw LinkDown() }
                try context.save()
            },
            fetch: { [unowned self] context, chats in
                if self.fetchFails { throw LinkDown() }
                return try context.fetch(chats)
            },
            pollSleep: { _ in await Task.yield() },
            loadSleep: { await waits.sleep($0) },
            sessionDeletionStore: PendingSessionDeletionStore(defaults: suite),
            hydrationCursorStore: HydrationCursorStore(defaults: suite),
            listSyncStore: ConversationSyncStore(defaults: suite),
            unsentFlags: UnsentFlagStore(defaults: suite),
            frugal: { [unowned self] in
                self.frugal ? FrugalPolicy(isActive: true, reason: .forced) : .off
            })
    }

    override func tearDown() async throws {
        UserDefaults.standard.removeObject(forKey: Self.etagKey)
        coordinator = nil
        context = nil
        bridge = nil
        waits = nil
    }

    // MARK: - The list: only what changed

    func testAfterAFullSyncARefreshAsksOnlyForWhatChanged() async throws {
        for n in 0..<120 { bridge.put(Self.chat(n)) }
        await refresh()
        XCTAssertEqual(try savedIds().count, 120)
        XCTAssertEqual(bridge.sent, [50, 70])

        bridge.put(Self.chat(60, title: "Renamed on the Mac"))
        await refresh()
        XCTAssertEqual(bridge.listCalls.last, "since a.120", "a pull to refresh is the same call")
        XCTAssertEqual(bridge.sent, [50, 70, 1], "one chat came down, not the list")
        XCTAssertEqual(try saved(60)?.aiTitle, "Renamed on the Mac")

        await refresh()
        XCTAssertEqual(bridge.listCalls.last, "since a.121", "and from there on")
        XCTAssertEqual(bridge.sent.last, 0)
    }

    func testTheTokenOutlivesTheApp() async throws {
        bridge.put(Self.chat(1))
        await refresh()
        coordinator = makeCoordinator()
        await refresh()
        XCTAssertEqual(bridge.listCalls.last, "since a.1")
    }

    func testAChangesAnswerNeverDeletesAChatItDoesNotName() async throws {
        for n in 0..<3 { bridge.put(Self.chat(n)) }
        await refresh()
        bridge.hide(Self.cid(1))
        bridge.delete(Self.cid(2))
        await refresh()
        XCTAssertEqual(bridge.listCalls.last, "since a.3")
        XCTAssertEqual(try savedIds(), [Self.cid(0), Self.cid(1)], "only the tombstone deleted")
    }

    func testAFailedSaveKeepsTheOldToken() async throws {
        bridge.put(Self.chat(1))
        await refresh()
        bridge.put(Self.chat(2))
        saveFails = true
        let loaded = await coordinator.refreshSessions(context: context)
        XCTAssertFalse(loaded)

        // The app is quit with the chat never saved, and has to be told about it again.
        context.rollback()
        saveFails = false
        coordinator = makeCoordinator()
        await refresh()
        XCTAssertEqual(bridge.listCalls.last, "since a.1")
        XCTAssertEqual(try savedIds(), [Self.cid(1), Self.cid(2)])
    }

    /// A full sync that is cut off has a token from its first page, which must not be kept: the
    /// chats on the later pages would never come.
    func testAFullSyncThatIsCutOffStoresNoToken() async throws {
        for n in 0..<120 { bridge.put(Self.chat(n)) }
        bridge.beforeList = { [bridge] in if bridge!.listCalls.last != "page 0" { throw LinkDown() } }
        let loaded = await coordinator.refreshSessions(context: context)
        XCTAssertFalse(loaded)
        bridge.beforeList = {}
        await refresh()
        XCTAssertEqual(try savedIds().count, 120)
    }

    /// Several pages of a full sync, with a change to a chat already read: the first page's token
    /// is the one that brings it.
    func testAChangeDuringAFullSyncComesWithTheNextRefresh() async throws {
        for n in 0..<120 { bridge.put(Self.chat(n)) }
        var changed = false
        bridge.beforeList = { [bridge] in
            guard bridge!.listCalls.last == "page 50", !changed else { return }
            changed = true
            bridge!.put(Self.chat(119, title: "Renamed meanwhile"))
        }
        await refresh()
        await refresh()
        XCTAssertEqual(bridge.listCalls.last, "since a.120")
        XCTAssertEqual(try saved(119)?.aiTitle, "Renamed meanwhile")
    }

    func testManyChangesComeAPageAtATimeAndAreKeptAsTheyCome() async throws {
        bridge.put(Self.chat(0))
        await refresh()
        for n in 1...120 { bridge.put(Self.chat(n)) }
        bridge.beforeList = { [bridge] in if bridge!.listCalls.last == "since a.51" { throw LinkDown() } }
        let loaded = await coordinator.refreshSessions(context: context)
        XCTAssertFalse(loaded)
        XCTAssertEqual(try savedIds().count, 51)

        bridge.beforeList = {}
        coordinator = makeCoordinator()
        await refresh()
        XCTAssertEqual(try savedIds().count, 121)
        XCTAssertEqual(bridge.sent, [1, 50, 50, 20], "the part that came was not sent again")
    }

    func testABridgeThatLostItsRecordIsReadInFull() async throws {
        for n in 0..<120 { bridge.put(Self.chat(n)) }
        await refresh()
        bridge.record = "b"
        bridge.put(Self.chat(200))
        await refresh()
        XCTAssertEqual(bridge.sent, [50, 70, 50, 71], "the whole list, a page at a time")
        XCTAssertEqual(try savedIds().count, 121)
        await refresh()
        XCTAssertEqual(bridge.listCalls.last, "since b.121", "and changes again after that")
    }

    func testAnOlderBridgeIsReadInFullAndThenByItsTag() async throws {
        for n in 0..<60 { bridge.put(Self.chat(n)) }
        await refresh()
        bridge.age = .beforeTokens
        bridge.put(Self.chat(200))
        await refresh()
        XCTAssertEqual(try savedIds().count, 61)
        await refresh()
        await refresh()
        XCTAssertEqual(bridge.listCalls.last, "tag \(bridge.tag)", "an unchanged list is one small call")
    }

    /// The token says what one store holds. On an empty one it would hide every chat.
    func testAStoreThatStartsEmptyIsReadInFull() async throws {
        for n in 0..<3 { bridge.put(Self.chat(n)) }
        await refresh()
        context = try Self.emptyStore()
        coordinator = makeCoordinator()
        await refresh()
        XCTAssertEqual(try savedIds().count, 3)
    }

    /// The full list used to show the bridge behind, and the star went up again. A list of
    /// changes never shows it, so the phone has to remember.
    func testAStarThatDidNotGoUpGoesWithTheNextRefresh() async throws {
        bridge.put(Self.chat(1))
        await refresh()
        let chat = try XCTUnwrap(held(1))
        chat.setFavorite(true, now: Date(timeIntervalSince1970: 9))
        try context.save()
        bridge.flagsFail = true
        coordinator.pushFavoriteChange(for: chat)
        await settle()

        bridge.flagsFail = false
        coordinator = makeCoordinator()
        await refresh()
        await until("the star went up") { !self.bridge.flagPushes.isEmpty }
        XCTAssertEqual(bridge.flagPushes, [FlagPush(conversationId: Self.cid(1),
                                                    favorite: FlagWrite(value: true, updatedMs: 9_000))])
        await until("nothing is left to send") { !self.coordinator.isPushingFlags }
        await refresh()
        await settle()
        XCTAssertEqual(bridge.flagPushes.count, 1, "once is enough")
    }

    /// A chat that could not be read just now is not a chat that is gone.
    func testAStarIsNotForgottenWhenTheStoreCannotBeRead() async throws {
        bridge.put(Self.chat(1))
        await refresh()
        let chat = try XCTUnwrap(held(1))
        chat.setFavorite(true, now: Date(timeIntervalSince1970: 9))
        try context.save()
        bridge.flagsFail = true
        coordinator.pushFavoriteChange(for: chat)
        await settle()

        bridge.flagsFail = false
        fetchFails = true
        await refresh()
        await settle()
        XCTAssertTrue(bridge.flagPushes.isEmpty)
        fetchFails = false
        await refresh()
        await until("the star went up") { !self.bridge.flagPushes.isEmpty }
    }

    /// Taken for an empty store, it would get a second copy of every chat in the list.
    func testAStoreThatCannotBeReadGetsNoSecondCopy() async throws {
        bridge.put(Self.chat(1))
        await refresh()
        bridge.put(Self.chat(1, title: "Renamed"))
        coordinator = makeCoordinator()
        fetchFails = true
        let loaded = await coordinator.refreshSessions(context: context)
        XCTAssertFalse(loaded)
        fetchFails = false
        await refresh()
        XCTAssertEqual(bridge.listCalls.last, "since a.1", "the change is asked for again")
        let chats = try context.fetch(FetchDescriptor<JesseThread>())
        XCTAssertEqual(chats.map(\.aiTitle), ["Renamed"])
    }

    // MARK: - A chat opens on its newest messages

    /// The cursor is kept outside the store, and says what an earlier one held.
    func testAChatInANewStoreLoadsItsHistoryAgain() async throws {
        bridge.put(Self.chat(1))
        bridge.transcripts[Self.cid(1)] = Self.turns(100)
        await refresh()
        await coordinator.hydrateOnOpen(thread: try XCTUnwrap(held(1)), context: context)

        context = try Self.emptyStore()
        coordinator = makeCoordinator()
        await refresh()
        let chat = try XCTUnwrap(held(1))
        await coordinator.hydrateOnOpen(thread: chat, context: context)
        XCTAssertEqual(texts(chat), Self.texts(70..<100))
        XCTAssertNotNil(chat.olderHistoryCursor)
        await coordinator.hydrateOnOpen(thread: chat, context: context)
        XCTAssertEqual(bridge.turnCalls.last, "after 100", "and only what is new after that")
    }

    func testAChatNeverOpenedShowsItsNewestPageWithoutTheRest() async throws {
        let chat = try adopted(turns: 100)
        await coordinator.hydrateOnOpen(thread: chat, context: context)
        XCTAssertEqual(bridge.turnCalls, ["last 30 before end"])
        XCTAssertEqual(texts(chat), Self.texts(70..<100))
        XCTAssertNotNil(chat.olderHistoryCursor, "and it knows there is more")
    }

    func testOlderPagesGoAboveInOrderWithoutTouchingUnreadOrActivity() async throws {
        let chat = try adopted(turns: 100)
        await coordinator.hydrateOnOpen(thread: chat, context: context)
        chat.markRead(nowMs: 1)
        let activity = chat.updatedAt, stamp = chat.lastReplyMs
        for shown in [40, 10, 0] {
            await coordinator.loadOlder(of: chat, context: context)
            XCTAssertEqual(texts(chat), Self.texts(shown..<100))
        }
        XCTAssertNil(chat.olderHistoryCursor, "that was the start")
        XCTAssertFalse(chat.hasUnreadReply)
        XCTAssertEqual(chat.lastReplyMs, stamp)
        XCTAssertEqual(chat.updatedAt, activity, "it does not move up the list")
        let calls = bridge.turnCalls.count
        await coordinator.loadOlder(of: chat, context: context)
        XCTAssertEqual(bridge.turnCalls.count, calls, "and nothing more is asked for")
    }

    /// Turns with no time of their own, which would otherwise all be dated now.
    func testOlderTurnsWithoutATimeStillGoAbove() async throws {
        let chat = try adopted(turns: 70, dated: false)
        await coordinator.hydrateOnOpen(thread: chat, context: context)
        await coordinator.loadOlder(of: chat, context: context)
        await coordinator.loadOlder(of: chat, context: context)
        XCTAssertEqual(texts(chat), Self.texts(0..<70))
    }

    func testTheNewestPageStaysWhenOlderOnesFail() async throws {
        frugal = false
        let chat = try adopted(turns: 100)
        bridge.beforePage = { if $0 != nil { throw LinkDown() } }
        await coordinator.hydrateOnOpen(thread: chat, context: context)
        XCTAssertNil(coordinator.transcriptLoadStates[chat.id], "the chat itself did load")
        await until("the failure is said") { self.coordinator.olderLoadStates[chat.id] == .failed }
        XCTAssertEqual(texts(chat), Self.texts(70..<100))
        XCTAssertEqual(waits.asked.suffix(3), [2, 5, 15], "after the usual tries")

        // Try again. Hold the pages that follow by themselves.
        waits.holds = true
        bridge.beforePage = { _ in }
        await coordinator.loadOlder(of: chat, context: context)
        XCTAssertNil(coordinator.olderLoadStates[chat.id])
        XCTAssertEqual(texts(chat).count, 60)
    }

    func testOlderPagesFollowByThemselvesUnlessDataIsToBeSaved() async throws {
        let chat = try adopted(turns: 100)
        await coordinator.hydrateOnOpen(thread: chat, context: context)
        await settle()
        XCTAssertEqual(texts(chat).count, 30, "saving data: only when scrolled to")

        frugal = false
        let other = try adopted(2, turns: 100)
        await coordinator.hydrateOnOpen(thread: other, context: context)
        await until("all of it") { other.turns.count == 100 }
        XCTAssertEqual(texts(other), Self.texts(0..<100))
    }

    func testAClosedChatStopsLoadingAndGoesOnWhenItIsOpenedAgain() async throws {
        frugal = false
        waits.holds = true
        let chat = try adopted(turns: 100)
        await coordinator.hydrateOnOpen(thread: chat, context: context)
        await until("it waits before the next page") { !self.waits.asked.isEmpty }
        coordinator.transcriptClosed(chat.id)
        await until("it stopped") { !self.coordinator.isLoadingHistoryInBackground(chat.id) }
        XCTAssertEqual(texts(chat).count, 30)

        // Another launch, days later.
        waits.holds = false
        coordinator = makeCoordinator()
        await coordinator.hydrateOnOpen(thread: chat, context: context)
        await until("all of it") { chat.turns.count == 100 }
        XCTAssertEqual(texts(chat), Self.texts(0..<100))
        XCTAssertFalse(bridge.turnCalls.contains("after start"), "never the whole history")
    }

    func testAPageThatCannotBeSavedIsNotLost() async throws {
        let chat = try adopted(turns: 70)
        await coordinator.hydrateOnOpen(thread: chat, context: context)
        saveFails = true
        await coordinator.loadOlder(of: chat, context: context)
        XCTAssertEqual(coordinator.olderLoadStates[chat.id], .failed)

        // Quit: what was not saved is gone, turns and place alike.
        context.rollback()
        saveFails = false
        let again = try XCTUnwrap(ModelContext(context.container).fetch(FetchDescriptor<JesseThread>()).first)
        XCTAssertEqual(again.turns.count, 30)
        XCTAssertEqual(again.olderHistoryCursor, "s:40", "still where the saved turns end")
    }

    /// A reply while older pages load: through the delta, once, at the bottom.
    func testAReplyWhileOlderPagesLoadAppearsOnce() async throws {
        let chat = try adopted(turns: 100)
        await coordinator.hydrateOnOpen(thread: chat, context: context)
        let gate = Gate()
        bridge.beforePage = { _ in await gate.wait() }
        let context = context!, coordinator = coordinator!
        let older = Task { await coordinator.loadOlder(of: chat, context: context) }
        await until("the older page is out") { self.bridge.turnCalls.count == 2 }

        bridge.reply = "answer 1"   // The same words as an old reply.
        coordinator.send(thread: chat, text: "question 0", voice: false, context: context)
        await until("the reply is in and matched") {
            chat.orderedTurns.last?.sourceKey == "s:101"
        }
        gate.open()
        await older.value
        await coordinator.loadOlder(of: chat, context: context)
        await coordinator.loadOlder(of: chat, context: context)
        await coordinator.hydrateOnOpen(thread: chat, context: context)

        XCTAssertEqual(texts(chat), Self.texts(0..<100) + ["question 0", "answer 1"])
        XCTAssertEqual(Set(chat.turns.compactMap(\.sourceKey)).count, 102)
    }

    /// Some segments come down whole with every delta. What is older than the first turn here
    /// then belongs to a page that has not come yet.
    func testADeltaThatRepeatsOldTurnsDoesNotPutThemAtTheBottom() async throws {
        let chat = try adopted(turns: 100)
        await coordinator.hydrateOnOpen(thread: chat, context: context)
        HydrationCursorStore(defaults: suite).setCursor(Self.cid(1), "0")
        await coordinator.hydrateOnOpen(thread: chat, context: context)
        XCTAssertEqual(texts(chat), Self.texts(70..<100))
        await coordinator.loadOlder(of: chat, context: context)
        XCTAssertEqual(texts(chat), Self.texts(40..<100))
    }

    /// Messages typed here before the history ever loaded are matched to their own lines, not to
    /// older ones with the same words.
    func testAMessageTypedHereIsMatchedToItsOwnLine() async throws {
        let chat = try adopted(turns: 0)
        let typed = Date()
        let older: [HydratedTurn] = (0..<40).map { (n: Int) -> HydratedTurn in
            let role: String = n % 2 == 0 ? "user" : "assistant"
            let minutes: Int = (n - 100) * 10
            return Self.turn(role, "ok", n, at: typed.addingTimeInterval(Double(minutes) * 60))
        }
        let own: [HydratedTurn] = [Self.turn("user", "ok", 40, at: typed.addingTimeInterval(2)),
                                   Self.turn("assistant", "done", 41, at: typed.addingTimeInterval(9))]
        bridge.transcripts[Self.cid(1)] = older + own
        let mine = Turn(role: .user, text: "ok", createdAt: typed)
        mine.thread = chat
        context.insert(mine)
        try context.save()

        await coordinator.hydrateOnOpen(thread: chat, context: context)
        await coordinator.loadOlder(of: chat, context: context)
        XCTAssertEqual(mine.sourceKey, "s:40")
        XCTAssertEqual(chat.orderedTurns.compactMap(\.sourceKey), (0..<42).map { "s:\($0)" })
    }

    func testAnOlderBridgeStillLoadsTheWholeChat() async throws {
        bridge.age = .beforeTokens
        let chat = try adopted(turns: 100)
        await coordinator.hydrateOnOpen(thread: chat, context: context)
        XCTAssertEqual(texts(chat), Self.texts(0..<100))
        XCTAssertNil(chat.olderHistoryCursor)
    }

    /// The bridge no longer knows the cursor, or no longer has pages: the rest comes whole.
    func testHistoryWhoseCursorIsRefusedStillArrives() async throws {
        let chat = try adopted(turns: 100)
        await coordinator.hydrateOnOpen(thread: chat, context: context)
        bridge.age = .beforeTokens
        await coordinator.loadOlder(of: chat, context: context)
        XCTAssertEqual(texts(chat), Self.texts(0..<100))

        bridge.age = .current
        let other = try adopted(2, turns: 100)
        await coordinator.hydrateOnOpen(thread: other, context: context)
        bridge.beforePage = { if $0 != nil { throw JesseError.badResponse(400, "") } }
        await coordinator.loadOlder(of: other, context: context)
        XCTAssertEqual(texts(other), Self.texts(0..<100))
        XCTAssertNil(other.olderHistoryCursor)
    }

    /// The whole history, under other names than the turns here have: the times tell what is older.
    func testAWholeHistoryUnderOtherKeysStillGoesAbove() async throws {
        let chat = try adopted(turns: 100)
        await coordinator.hydrateOnOpen(thread: chat, context: context)
        bridge.age = .beforeTokens
        bridge.transcripts[Self.cid(1)] = Self.turns(100).map(Self.renamed)
        await coordinator.loadOlder(of: chat, context: context)
        XCTAssertEqual(texts(chat), Self.texts(0..<100))
        XCTAssertNil(chat.olderHistoryCursor)
    }

    /// Without times nothing can tell, so nothing is added and nothing is called complete.
    func testAWholeHistoryThatCannotBePlacedIsNotCalledComplete() async throws {
        let chat = try adopted(turns: 100, dated: false)
        await coordinator.hydrateOnOpen(thread: chat, context: context)
        bridge.age = .beforeTokens
        bridge.transcripts[Self.cid(1)] = Self.turns(100, dated: false).map(Self.renamed)
        await coordinator.loadOlder(of: chat, context: context)
        XCTAssertEqual(coordinator.olderLoadStates[chat.id], .failed)
        XCTAssertEqual(texts(chat), Self.texts(70..<100))
        XCTAssertEqual(chat.olderHistoryCursor, "s:70")
    }

    /// A turn held from further up, as after two copies of a chat were merged.
    func testAWholeHistoryFillsTheGapsAroundATurnThatIsHere() async throws {
        let chat = try adopted(turns: 100)
        await coordinator.hydrateOnOpen(thread: chat, context: context)
        let early = TranscriptMerge.newTurn(from: Self.turns(100)[5])
        early.thread = chat
        context.insert(early)
        try context.save()
        bridge.age = .beforeTokens
        await coordinator.loadOlder(of: chat, context: context)
        XCTAssertEqual(texts(chat), Self.texts(0..<100))
    }

    func testATappedNotificationOpensOnTheNewestPage() async throws {
        bridge.transcripts[Self.cid(7)] = Self.turns(100)
        let tap = PushTap(jobId: nil, conversationId: Self.cid(7))
        let opened = await coordinator.thread(forTap: tap, liveThreadID: nil, context: context)
        let chat = try XCTUnwrap(opened)
        XCTAssertEqual(bridge.turnCalls, ["last 30 before end"])
        XCTAssertEqual(texts(chat), Self.texts(70..<100))
        XCTAssertEqual(chat.title, "", "its first message is not here, so it gives no name")
    }

    /// The opening turn decides the folded prompt row, the share text and the title.
    func testNothingTakesTheFirstTurnHereForTheOpeningOne() async throws {
        let chat = try adopted(turns: 100)
        chat.sentFor = "Morning routine"
        await coordinator.hydrateOnOpen(thread: chat, context: context)
        guard case .user = TranscriptItem.items(chat.orderedTurns).first else {
            return XCTFail("an ordinary bubble")
        }
        XCTAssertTrue(chat.sharedTranscript.hasPrefix(JesseThread.olderHistoryMissing))
        coordinator.ensureTitle(for: chat, context: context)
        await settle()
        XCTAssertEqual(bridge.titles, 0, "no title is made from the end of a chat")

        while chat.olderHistoryCursor != nil { await coordinator.loadOlder(of: chat, context: context) }
        guard case .prompt = TranscriptItem.items(chat.orderedTurns).first else {
            return XCTFail("the prompt that opened it")
        }
        XCTAssertFalse(chat.sharedTranscript.contains(JesseThread.olderHistoryMissing))
    }

    // MARK: - When the top is near

    func testTheTopIsNearWithinOneScreen() {
        XCTAssertTrue(TranscriptScroll.isNearTop(contentOffsetY: 0, containerHeight: 600))
        XCTAssertTrue(TranscriptScroll.isNearTop(contentOffsetY: 599, containerHeight: 600))
        XCTAssertFalse(TranscriptScroll.isNearTop(contentOffsetY: 600, containerHeight: 600))
    }

    /// From the moment a finger moves the chat until it comes to rest, an older page must not
    /// send it back to the end.
    func testAChatBeingScrolledDoesNotRestAtItsEnd() {
        for phase in [ScrollPhase.interacting, .decelerating] {
            XCTAssertEqual(TranscriptScroll.restsAtEnd(phase: phase, isAtBottom: true), false)
        }
        XCTAssertEqual(TranscriptScroll.restsAtEnd(phase: .idle, isAtBottom: true), true)
        XCTAssertEqual(TranscriptScroll.restsAtEnd(phase: .idle, isAtBottom: false), false)
        XCTAssertNil(TranscriptScroll.restsAtEnd(phase: .animating, isAtBottom: false), "the app's own scroll")
    }

    // MARK: - Fixtures

    private static func renamed(_ t: HydratedTurn) -> HydratedTurn {
        HydratedTurn(role: t.role, text: t.text, timestamp: t.timestamp, turnKey: "other-" + t.turnKey)
    }

    private func refresh(line: UInt = #line) async {
        let loaded = await coordinator.refreshSessions(context: context)
        XCTAssertTrue(loaded, "the refresh", line: line)
    }

    private static func cid(_ n: Int) -> String {
        String(format: "%08x-2222-4333-8444-555555555555", n)
    }

    private static func chat(_ n: Int, title: String? = nil) -> ConversationSummary {
        ConversationSummary(conversationId: cid(n), lastModified: 1_700_000_000 + UInt64(n),
                            firstMessage: "Question \(n)", title: title,
                            registeredMs: 1_700_000_000_000)
    }

    nonisolated fileprivate static func turn(_ role: String, _ text: String, _ n: Int,
                                             at date: Date?) -> HydratedTurn {
        let iso = ISO8601DateFormatter()
        iso.formatOptions = [.withInternetDateTime, .withFractionalSeconds]
        return HydratedTurn(role: role, text: text, timestamp: date.map { iso.string(from: $0) },
                            turnKey: "s:\(n)")
    }

    /// Questions and answers, one a minute, long ago.
    private static func turns(_ count: Int, dated: Bool = true) -> [HydratedTurn] {
        (0..<count).map {
            turn($0 % 2 == 0 ? "user" : "assistant", text($0), $0,
                 at: dated ? Date(timeIntervalSince1970: 1_700_000_000 + Double($0) * 60) : nil)
        }
    }
    private static func text(_ n: Int) -> String { (n % 2 == 0 ? "question " : "answer ") + "\(n)" }
    private static func texts(_ range: Range<Int>) -> [String] { range.map(text) }
    private func texts(_ chat: JesseThread) -> [String] { chat.orderedTurns.map(\.text) }

    private func adopted(_ n: Int = 1, turns: Int, dated: Bool = true) throws -> JesseThread {
        bridge.transcripts[Self.cid(n)] = Self.turns(turns, dated: dated)
        let chat = JesseThread(mode: .ask)
        chat.conversationId = Self.cid(n)
        chat.registeredAt = Date(timeIntervalSince1970: 1_700_000_000)
        context.insert(chat)
        try context.save()
        return chat
    }

    private func held(_ n: Int) throws -> JesseThread? {
        try context.fetch(FetchDescriptor<JesseThread>()).first { $0.conversationId == Self.cid(n) }
    }

    /// What a second context reads, which is only what was saved.
    private func savedIds() throws -> Set<String> {
        Set(try ModelContext(context.container).fetch(FetchDescriptor<JesseThread>())
            .compactMap(\.conversationId))
    }
    private func saved(_ n: Int) throws -> JesseThread? {
        try ModelContext(context.container).fetch(FetchDescriptor<JesseThread>())
            .first { $0.conversationId == Self.cid(n) }
    }

    /// Let whatever was started without being waited for run as far as it can.
    private func settle() async { for _ in 0..<200 { await Task.yield() } }

    private func until(_ what: String, _ condition: () -> Bool) async {
        let deadline = Date().addingTimeInterval(10)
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
