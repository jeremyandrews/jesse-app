import XCTest
@testable import JesseNetworking

/// The paged pull of the conversation list: what the client asks the bridge for, and the
/// bookkeeping that decides when a pull has every chat. The bridge cuts each page from the list
/// as it is at that moment, so a chat can move between two calls.
final class ConversationPagingTests: XCTestCase {

    // MARK: - The bookkeeping

    private func row(_ n: Int) -> ConversationSummary { ConversationSummary(conversationId: "c\(n)") }

    /// What the bridge would answer for `list` at this pull's position.
    private func cut(_ list: [Int], _ pull: ConversationPull, deleted: [Int] = [],
                     etag: String? = nil) -> ConversationsPage {
        let rows = list.dropFirst(pull.offset).prefix(pull.limit)
        return ConversationsPage(conversations: rows.map(row),
                                 deleted: deleted.map {
                                     ConversationTombstone(conversationId: "c\($0)", deletedMs: 1)
                                 },
                                 etag: etag, total: list.count,
                                 hasMore: pull.offset + rows.count < list.count)
    }

    func testTheFirstPageIsTheFiftyNewestAndTheRestFollow() {
        let list = Array(0..<1_200)
        var pull = ConversationPull()
        XCTAssertEqual(pull.limit, 50)
        pull.take(cut(list, pull, etag: "e"))
        XCTAssertEqual(pull.offset, 50)
        XCTAssertFalse(pull.isFinished)
        var calls = 1
        while !pull.isFinished {
            pull.take(cut(list, pull))
            calls += 1
        }
        XCTAssertTrue(pull.isComplete)
        XCTAssertEqual(pull.etag, "e", "the tag of the list as it was when the pull began")
        XCTAssertEqual(calls, 4, "a page counts against the bridge's rate limit, so few of them")
    }

    /// A chat further down gets a reply after the first page was read: it is now at the top, so
    /// no later page has it. The pull reads the top again.
    func testAChatThatMovesToTheTopDuringAPullIsStillSeen() {
        var list = Array(0..<120)
        var pull = ConversationPull()
        pull.take(cut(list, pull))
        list.removeAll { $0 == 100 }
        list.insert(100, at: 0)
        var seen: [String] = []
        while !pull.isFinished {
            let page = cut(list, pull)
            seen += page.conversations.map(\.conversationId)
            pull.take(page)
        }
        XCTAssertTrue(pull.isComplete)
        XCTAssertTrue(seen.contains("c100"))
    }

    /// A deletion shifts the rest UP by one, past the edge of a page already read.
    func testAChatThatSlipsUpAcrossAPageEdgeIsStillSeen() {
        var list = Array(0..<120)
        var pull = ConversationPull()
        pull.take(cut(list, pull))
        list.removeAll { $0 == 3 }
        var seen: [String] = []
        while !pull.isFinished {
            let page = cut(list, pull, deleted: [3])
            seen += page.conversations.map(\.conversationId)
            pull.take(page)
        }
        XCTAssertTrue(pull.isComplete)
        XCTAssertTrue(seen.contains("c50"), "c50 slid onto the first page after it was read")
    }

    /// A list that never holds still must not be read for ever; it ends without a claim to be
    /// complete, so no tag is stored and the next pull reads it again.
    func testAPullThatCannotCatchUpEndsIncomplete() {
        var pull = ConversationPull()
        var calls = 0
        while !pull.isFinished, calls < 100 {
            pull.take(ConversationsPage(conversations: [row(0)], deleted: [], etag: nil,
                                        total: 9, hasMore: false))
            calls += 1
        }
        XCTAssertTrue(pull.isFinished)
        XCTAssertFalse(pull.isComplete)
        XCTAssertEqual(calls, ConversationPull.maxSweeps)
    }

    /// A chat that is back in the list after it was deleted is there, whatever its old tombstone
    /// says: it must not leave every pull one short.
    func testAListedChatWithAnOldTombstoneIsCounted() {
        let old = [ConversationTombstone(conversationId: "c1", deletedMs: 1)]
        let rows = (0..<60).map { ConversationSummary(conversationId: "c\($0)") }
        var pull = ConversationPull()
        pull.take(ConversationsPage(conversations: Array(rows[..<50]), deleted: old, etag: "e",
                                    total: 60, hasMore: true))
        pull.take(ConversationsPage(conversations: Array(rows[50...]), deleted: old, etag: nil,
                                    total: 60, hasMore: false))
        XCTAssertTrue(pull.isComplete)
    }

    /// A bridge that predates paging ignores `limit` and answers with everything.
    func testAnOlderBridgeIsReadInOneCall() {
        var pull = ConversationPull()
        pull.take(ConversationsPage(conversations: (0..<300).map(row), deleted: [], etag: "e",
                                    total: nil, hasMore: false))
        XCTAssertTrue(pull.isFinished)
        XCTAssertTrue(pull.isComplete)
    }

    // MARK: - The wire

    override func setUp() {
        super.setUp()
        ListStubURLProtocol.reset()
    }

    private func client() -> JesseBridgeClient {
        let c = URLSessionConfiguration.ephemeral
        c.protocolClasses = [ListStubURLProtocol.self]
        return JesseBridgeClient(config: JesseConfig(host: "studio", port: 8765, token: "tok"),
                                 session: URLSession(configuration: c))
    }

    /// Nothing changed is one call with no body, whatever the list's size. The tag is the WHOLE
    /// list's: a first page's own tag would miss a star or a title further down.
    func testAnUnchangedListCostsOneBodilessCall() async throws {
        ListStubURLProtocol.answer = { _ in (304, [:], "") }
        let result = try await client().firstConversationsPage(etag: "\"e1\"", limit: 50)
        XCTAssertEqual(result, .notModified)
        XCTAssertEqual(ListStubURLProtocol.requests.map(\.httpMethod), ["HEAD"])
        let head = try XCTUnwrap(ListStubURLProtocol.requests.first)
        XCTAssertNil(head.url?.query, "the whole list, not a page of it")
        XCTAssertEqual(head.value(forHTTPHeaderField: "If-None-Match"), "\"e1\"")
    }

    func testAChangedListIsReadAPageAtATimeUnderTheWholeListsTag() async throws {
        ListStubURLProtocol.answer = { req in
            req.httpMethod == "HEAD"
                ? (200, ["ETag": "\"whole\""], "")
                : (200, ["ETag": "\"page\""],
                   #"{"conversations":[{"conversation_id":"c1"}],"deleted":[],"total":80,"has_more":true}"#)
        }
        guard case let .page(first) = try await client()
            .firstConversationsPage(etag: "\"old\"", limit: 50) else { return XCTFail("a page") }
        XCTAssertEqual(first.etag, "\"whole\"")
        XCTAssertEqual(first.total, 80)
        XCTAssertTrue(first.hasMore)
        XCTAssertEqual(ListStubURLProtocol.requests.last?.url?.query, "limit=50&offset=0&changes_since=",
                       "the first page asks for a sync token too")

        _ = try await client().conversationsPage(limit: 500, offset: 50)
        XCTAssertEqual(ListStubURLProtocol.requests.last?.url?.query, "limit=500&offset=50")
    }

    // MARK: - Only what changed

    private func changes(_ rows: [Int], token: String?, more: Bool = false) -> ConversationsPage {
        ConversationsPage(conversations: rows.map(row), deleted: [], etag: nil, total: rows.count,
                          hasMore: more, syncToken: token, isChanges: true)
    }

    func testChangesAreThePullAndMoveTheTokenPageByPage() {
        var pull = ConversationPull(changesSince: "a.1")
        XCTAssertEqual(pull.changesSince, "a.1")
        pull.take(changes([1, 2], token: "a.3", more: true))
        XCTAssertEqual(pull.token, "a.3", "what came is saved, so its token may be")
        XCTAssertFalse(pull.isFinished)
        pull.take(changes([3], token: "a.4"))
        XCTAssertTrue(pull.isComplete)
        XCTAssertEqual(pull.token, "a.4")
    }

    /// The bridge does not know the token, or is too old to know tokens: its answer is the first
    /// page of the list, and the rest is read as ever.
    func testAnAnswerThatIsNotChangesIsTheFirstPageOfTheList() {
        let list = Array(0..<120)
        var pull = ConversationPull(changesSince: "a.1")
        pull.take(ConversationsPage(conversations: list.prefix(50).map(row), deleted: [], etag: nil,
                                    total: 120, hasMore: true, syncToken: "b.9"))
        XCTAssertNil(pull.changesSince)
        XCTAssertEqual(pull.offset, 50)
        XCTAssertNil(pull.token, "not until the whole list is in")
        pull.take(cut(list, pull))
        XCTAssertTrue(pull.isComplete)
        XCTAssertEqual(pull.token, "b.9", "the first page's, which is the oldest")

        var old = ConversationPull(changesSince: "a.1")
        old.take(ConversationsPage(conversations: list.map(row), deleted: [], etag: nil))
        XCTAssertTrue(old.isComplete)
        XCTAssertNil(old.token)
    }

    func testChangesThatLeadNowhereEndInTheWholeList() {
        for stuck in [changes([1], token: "a.1", more: true), changes([1], token: nil)] {
            var pull = ConversationPull(changesSince: "a.1")
            pull.take(stuck)
            XCTAssertFalse(pull.isFinished)
            XCTAssertTrue(pull.isAtStart)
            XCTAssertNil(pull.changesSince)
        }
    }

    func testAskingForChanges() async throws {
        ListStubURLProtocol.answer = { _ in
            (200, [:], #"{"conversations":[],"deleted":[],"total":0,"has_more":false,"full":false,"sync_token":"a.4"}"#)
        }
        let page = try await client().conversationChanges(since: "a.3", limit: 50)
        XCTAssertTrue(page.isChanges)
        XCTAssertEqual(page.syncToken, "a.4")
        XCTAssertEqual(ListStubURLProtocol.requests.map { $0.url?.query }, ["changes_since=a.3&limit=50"])

        for body in [#"{"conversations":[],"deleted":[],"full":true,"sync_token":"b.1"}"#,
                     #"{"conversations":[],"deleted":[]}"#] {
            ListStubURLProtocol.answer = { _ in (200, [:], body) }
            let page = try await client().conversationChanges(since: "a.3", limit: 50)
            XCTAssertFalse(page.isChanges, body)
        }
    }

    func testAskingForAPageOfATranscript() async throws {
        ListStubURLProtocol.answer = { _ in
            (200, [:], #"{"conversation_id":"c","turns":[],"next_cursor":"0:9","has_older":true,"before":"s:40"}"#)
        }
        let newest = try await client().hydratePage(conversationId: "c", last: 30, before: nil)
        XCTAssertTrue(newest.isPage)
        XCTAssertEqual(newest.before, "s:40")
        XCTAssertEqual(newest.nextCursor, "0:9")
        _ = try await client().hydratePage(conversationId: "c", last: 30, before: "s:40")
        XCTAssertEqual(ListStubURLProtocol.requests.map { $0.url?.query }, ["last=30", "last=30&before=s:40"])

        // A bridge without pages answers with everything.
        ListStubURLProtocol.answer = { _ in
            (200, [:], #"{"conversation_id":"c","turns":[],"next_cursor":"0:9"}"#)
        }
        let whole = try await client().hydratePage(conversationId: "c", last: 30, before: nil)
        XCTAssertFalse(whole.isPage)
        XCTAssertNil(whole.before)
    }

    // MARK: - The session

    func testTheListAndTranscriptSessionAllowsASlowLink() {
        let c = JesseBridgeClient.loadingSession.configuration
        XCTAssertEqual(c.timeoutIntervalForRequest, 60)
        XCTAssertEqual(c.timeoutIntervalForResource, 300)
        XCTAssertFalse(c.waitsForConnectivity)
        let production = JesseBridgeClient(config: JesseConfig(host: "h", port: 1, token: "t"))
        XCTAssertTrue(production.loadSession === JesseBridgeClient.loadingSession)
        XCTAssertTrue(production.session === JesseBridgeClient.boundedSession,
                      "every other short call keeps its own")
    }
}

/// Answers every request from a closure and records what was asked.
final class ListStubURLProtocol: URLProtocol {
    typealias Answer = @Sendable (URLRequest) -> (status: Int, headers: [String: String], body: String)
    private static let lock = NSLock()
    nonisolated(unsafe) private static var _requests: [URLRequest] = []
    nonisolated(unsafe) static var answer: Answer = { _ in (200, [:], "{}") }

    static var requests: [URLRequest] { lock.withLock { _requests } }
    static func reset() { lock.withLock { _requests = [] } }

    override class func canInit(with request: URLRequest) -> Bool { true }
    override class func canonicalRequest(for request: URLRequest) -> URLRequest { request }
    override func stopLoading() {}

    override func startLoading() {
        Self.lock.withLock { Self._requests.append(request) }
        let (status, headers, body) = Self.answer(request)
        let http = HTTPURLResponse(url: request.url!, statusCode: status, httpVersion: "HTTP/1.1",
                                   headerFields: headers)!
        client?.urlProtocol(self, didReceive: http, cacheStoragePolicy: .notAllowed)
        client?.urlProtocol(self, didLoad: Data(body.utf8))
        client?.urlProtocolDidFinishLoading(self)
    }
}
