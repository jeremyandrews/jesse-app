import Foundation
import XCTest

/// The Chats list, a chat and a tapped notification over a link that is slow and drops answers,
/// against a stub bridge holding 1,200 invented chats and an app that starts with none.
///
/// Every answer takes a second, and what the stub drops it drops by closing the connection. The
/// app's own retries (2, 5 and 15 seconds) run for real, so each failure takes 22 seconds to
/// show.
///
/// With `TEST_RUNNER_SY2_SHOTS_DIR=<dir>` on the `xcodebuild test` command line the screens are
/// also written there as PNGs.
final class SlowLinkUITests: XCTestCase {

    private static let listFailed = "Could not load new chats. Pull to try again."
    private static let chatFailed = "Could not load this chat"
    private static let offline = "Can't reach Jesse. Check that your Mac is on and connected."
    /// The retries, plus a slow simulator.
    private static let patience: TimeInterval = 90

    private var stub: SlowBridgeStub!
    private var app: XCUIApplication!

    override func setUpWithError() throws {
        try super.setUpWithError()
        continueAfterFailure = false
        stub = try SlowBridgeStub(count: 1_200)
        app = XCUIApplication()
        app.launchEnvironment["JESSE_UITEST_BRIDGE"] = "127.0.0.1,\(stub.port),stub-token"
        app.launchEnvironment["JESSE_UITEST_EMPTY_STORE"] = "1"
        app.launchEnvironment["JESSE_MUTE"] = "1"
    }

    override func tearDownWithError() throws {
        app?.terminate()
        stub?.stop()
        try super.tearDownWithError()
    }

    func testTheNewestChatsComeFirstAndTheRestFollowOnceTheLinkRecovers() {
        stub.drop = [.laterPages]
        app.launch()

        let newest = app.staticTexts[stub.title(0)]
        XCTAssertTrue(newest.waitForExistence(timeout: Self.patience), "the newest chat")
        let failed = app.staticTexts[Self.listFailed]
        XCTAssertTrue(failed.waitForExistence(timeout: Self.patience), "the failure is said")
        XCTAssertTrue(newest.exists, "above the chats that did load")
        XCTAssertFalse(app.staticTexts[Self.offline].exists, "the bridge answers, so no banner")
        XCTAssertEqual(stub.served, 50, "the first page is the 50 newest")
        shot("1-new-chats-not-loaded")

        stub.drop = []
        // A slow drag of the list itself, held at the end: a flick does not reach the refresh.
        newest.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5))
            .press(forDuration: 0.1, thenDragTo: app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.95)),
                   withVelocity: .slow, thenHoldForDuration: 0.5)
        XCTAssertTrue(failed.waitForNonExistence(timeout: Self.patience), "a success clears the line")
        XCTAssertEqual(stub.served, 1_200, "and every chat came down")
        // The oldest are in the last month folder, which was not there before.
        let oldest = app.descendants(matching: .any)
            .matching(NSPredicate(format: "label BEGINSWITH %@", stub.month(1_199))).firstMatch
        shot("2-chats-loaded")
        for _ in 0..<12 where !(oldest.exists && oldest.isHittable) { app.swipeUp() }
        XCTAssertTrue(oldest.exists, "the folder of the oldest chats, \(stub.month(1_199))")
    }

    func testAChatThatDidNotLoadOffersTryAgain() {
        stub.drop = [.transcripts]
        app.launch()
        let row = app.staticTexts[stub.title(0)]
        XCTAssertTrue(row.waitForExistence(timeout: Self.patience))
        row.tap()

        let again = app.buttons["Try again"]
        XCTAssertTrue(again.waitForExistence(timeout: Self.patience), "Try again")
        XCTAssertTrue(app.staticTexts[Self.chatFailed].exists)
        shot("3-chat-not-loaded")

        stub.drop = []
        again.tap()
        XCTAssertTrue(message(stub.question(0)).waitForExistence(timeout: Self.patience),
                      "the chat, after the retry")
        XCTAssertFalse(app.staticTexts[Self.chatFailed].exists)
        shot("4-chat-loaded-after-retry")
    }

    func testATappedNotificationOpensItsChatWhileTheListFails() {
        stub.drop = [.firstPage, .laterPages]
        app.launchEnvironment["JESSE_UITEST_TAP"] = stub.id(700)
        app.launch()
        // Jesse's reply is on no list row, so seeing it means the chat itself is open.
        XCTAssertTrue(message(SlowBridgeStub.replyEnd).waitForExistence(timeout: Self.patience),
                      "the tapped chat")
        XCTAssertTrue(message(stub.question(700)).exists)
        XCTAssertTrue(app.textViews["composer.input"].exists)
        XCTAssertEqual(stub.served, 0, "with no list at all")
    }

    private func message(_ text: String) -> XCUIElement {
        app.descendants(matching: .any)
            .matching(NSPredicate(format: "label CONTAINS %@ OR value CONTAINS %@", text, text)).firstMatch
    }

    private func shot(_ name: String) {
        RunLoop.current.run(until: Date().addingTimeInterval(1.5))
        let png = app.screenshot().pngRepresentation
        let attachment = XCTAttachment(data: png, uniformTypeIdentifier: "public.png")
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
        if let dir = ProcessInfo.processInfo.environment["SY2_SHOTS_DIR"] {
            try? png.write(to: URL(fileURLWithPath: dir).appendingPathComponent("\(name).png"))
        }
    }
}

/// A loopback bridge in the test runner that serves its list a page at a time, late, and drops
/// what it is told to. BSD sockets, for the reason `ScaleStub` gives. Ids and the list's tag are
/// new for each stub, so nothing an earlier run left in the app's defaults matches them.
final class SlowBridgeStub: @unchecked Sendable {

    enum Call { case firstPage, laterPages, transcripts, olderPages }

    /// With sync tokens and transcript pages. Off, it is a bridge from before both.
    var isCurrent = false
    /// How long every answer takes.
    var delay: TimeInterval = 1
    /// The long chat is nearly all narration, which folds: a page of it is a few lines.
    var isFolded = false

    let port: UInt16
    private let count: Int
    private let run = UInt32.random(in: 1...UInt32.max)
    private let started = Date()
    private let lock = NSLock()
    private var listenFD: Int32 = -1
    private var dropped: Set<Call> = []
    private var servedRows: Set<Int> = []

    var drop: Set<Call> {
        get { lock.withLock { dropped } }
        set { lock.withLock { dropped = newValue } }
    }

    private let olderPages = NSCondition()
    private var olderPagesHeld = false
    /// While true an older page that was asked for is on its way but does not arrive; setting it
    /// back to false sends the rest. So a test looks at a page on its way for as long as the
    /// looking takes, instead of hoping to be done within a delay.
    ///
    /// The answer has begun meanwhile, and a space (which JSON allows in front) follows every
    /// second: the app gives up on a transcript after 60 seconds without a byte and asks again,
    /// which would be one call more than the test counts. Its limit for a whole answer, five
    /// minutes, still applies.
    var holdsOlderPages: Bool {
        get { olderPages.withLock { olderPagesHeld } }
        set { olderPages.withLock { olderPagesHeld = newValue; olderPages.broadcast() } }
    }

    private var asked: [String] = []
    /// Every list and transcript call, as path and query, oldest first.
    var calls: [String] { lock.withLock { asked } }
    /// How many chats, and how many bytes, each list answer carried.
    private var answers: [(chats: Int, bytes: Int)] = []
    var listAnswers: [(chats: Int, bytes: Int)] { lock.withLock { answers } }

    private var renamed: [(chat: Int, title: String)] = []
    /// Something happened to a chat elsewhere: it has a new title, and a reply a moment ago.
    func rename(_ i: Int, _ title: String) { lock.withLock { renamed.append((i, title)) } }
    private var token: String { "\(run).\(lock.withLock { renamed.count })" }

    /// How many different chats have been sent down.
    var served: Int { lock.withLock { servedRows.count } }

    init(count: Int) throws {
        self.count = count
        let fd = socket(AF_INET, SOCK_STREAM, 0)
        guard fd >= 0 else { throw Self.err("socket") }
        var yes: Int32 = 1
        setsockopt(fd, SOL_SOCKET, SO_REUSEADDR, &yes, socklen_t(MemoryLayout<Int32>.size))
        var addr = sockaddr_in()
        addr.sin_family = sa_family_t(AF_INET)
        addr.sin_addr.s_addr = inet_addr("127.0.0.1")
        addr.sin_len = UInt8(MemoryLayout<sockaddr_in>.size)
        var len = socklen_t(MemoryLayout<sockaddr_in>.size)
        let ready = withUnsafeMutablePointer(to: &addr) {
            $0.withMemoryRebound(to: sockaddr.self, capacity: 1) {
                bind(fd, $0, len) == 0 && listen(fd, 32) == 0 && getsockname(fd, $0, &len) == 0
            }
        }
        guard ready else { close(fd); throw Self.err("bind, listen or getsockname") }
        port = UInt16(bigEndian: addr.sin_port)
        listenFD = fd
        Thread.detachNewThread { [weak self] in
            while true {
                let conn = accept(fd, nil, nil)
                guard conn >= 0 else { return }
                // A write to a connection the app has given up on is an error, not a signal.
                var on: Int32 = 1
                setsockopt(conn, SOL_SOCKET, SO_NOSIGPIPE, &on, socklen_t(MemoryLayout<Int32>.size))
                Thread.detachNewThread {
                    self?.serve(conn)
                    close(conn)
                }
            }
        }
    }

    func stop() {
        holdsOlderPages = false
        let fd = lock.withLock { () -> Int32 in
            defer { listenFD = -1 }
            return listenFD
        }
        if fd >= 0 { close(fd) }
    }

    // MARK: - The invented chats, newest first

    private static let subjects = [
        "Kiln controller wiring", "Marathon taper week", "Fiber rebrand copy", "Garden irrigation",
        "Italian residency forms", "Pizza dough hydration", "Vendor contract review",
        "Brisket timing for Saturday", "Board meeting prep", "Bike fit notes", "Workshop dust collection",
        "Spring hiring plan", "Boat winter storage", "Conference talk outline", "Tile order quantities",
        "Sourdough starter schedule",
    ]

    private func subject(_ i: Int) -> String { Self.subjects[i % Self.subjects.count] }
    func id(_ i: Int) -> String { String(format: "%08x-%04x-4000-8000-000000000000", run, i) }
    func title(_ i: Int) -> String {
        if let new = lock.withLock({ renamed.last { $0.chat == i }?.title }) { return new }
        return i < Self.subjects.count ? subject(i) : "\(subject(i)), part \(i / Self.subjects.count + 1)"
    }
    func question(_ i: Int) -> String { "Where did we land on \(subject(i).lowercased())?" }

    /// Seven today, then about two a day, so the months fold as they do on a real phone.
    private func date(_ i: Int) -> Date {
        started.addingTimeInterval(i < 7 ? Double(-60 * (i + 1)) : Double(-86_400 * 4 - 43_200 * (i - 7)))
    }

    func month(_ i: Int) -> String {
        let formatter = DateFormatter()
        formatter.dateFormat = "LLLL yyyy"
        return formatter.string(from: date(i))
    }

    private func list(offset: Int, limit: Int, since: String?) -> String {
        guard isCurrent, let since else {
            let rows = Array(offset..<min(count, offset + limit))
            return list(rows, ["total": count, "has_more": offset + rows.count < count])
        }
        let sent = since.split(separator: ".")
        if sent.count == 2, sent[0] == "\(run)", let seen = Int(sent[1]) {
            let rows = lock.withLock { Array(Set(renamed.dropFirst(seen).map(\.chat))) }
            return list(rows, ["total": rows.count, "has_more": false, "full": false, "sync_token": token])
        }
        let rows = Array(0..<min(count, limit))
        return list(rows, ["total": count, "has_more": rows.count < count, "full": true,
                           "sync_token": token])
    }

    private func list(_ rows: [Int], _ rest: [String: Any]) -> String {
        lock.withLock { servedRows.formUnion(rows) }
        let chats: [[String: Any]] = rows.map { i in
            let isNew = lock.withLock { renamed.contains { $0.chat == i } }
            let ms = Int((isNew ? started : date(i)).timeIntervalSince1970 * 1000)
            return ["conversation_id": id(i), "session_id": "sess-\(run)-\(i)",
                    "session_ids": ["sess-\(run)-\(i)"], "last_modified": ms / 1000,
                    "first_message": question(i), "title": title(i),
                    "favorite": i % 25 == 4, "favorite_updated_ms": i % 25 == 4 ? ms : 0,
                    "archived": false, "archived_updated_ms": 0,
                    "last_reply_ms": ms, "read_through_ms": i == 1 ? 0 : ms,
                    "read_updated_ms": i == 1 ? 0 : ms, "registered_ms": ms]
        }
        let body = Self.json(rest.merging(["conversations": chats, "deleted": []]) { a, _ in a })
        lock.withLock { answers.append((rows.count, body.utf8.count)) }
        return body
    }

    // MARK: - One long chat

    static let longTurns = 120
    static func longText(_ n: Int) -> String {
        if n % 2 == 0 {
            return "Step \(n): " + ["what do I check next?", "the relay clicks but nothing heats.",
                                    "it reads 20 degrees high.", "done, what is after that?"][n / 2 % 4]
        }
        return """
        Step \(n): that is the expected reading.

        - Leave the breaker off while the cover is open.
        - Note the value before you move the lead.

        Then go on to the next terminal.
        """
    }

    /// A page of chat 0, cut the way the bridge cuts it.
    private func longTranscript(last: Int, before: String?) -> String {
        let end = before.flatMap { $0.split(separator: ":").last }.flatMap { Int($0) } ?? Self.longTurns
        let first = max(0, end - last)
        let iso = ISO8601DateFormatter()
        let turns = (first..<end).map { (n: Int) -> [String: Any] in
            let role: String = n % 2 == 0 && !isFolded ? "user" : "assistant"
            let narration: Bool = isFolded && n % 30 != 29
            let minutes: Int = n - Self.longTurns
            let at: Date = started.addingTimeInterval(Double(minutes) * 60)
            return ["role": role, "text": Self.longText(n), "narration": narration,
                    "turn_key": "sess-\(run)-0:\(n)", "timestamp": iso.string(from: at)]
        }
        return Self.json(["conversation_id": id(0), "next_cursor": "0:\(Self.longTurns)", "turns": turns,
                          "has_older": first > 0,
                          "before": first > 0 ? "sess-\(run)-0:\(first)" as Any : NSNull()])
    }

    static let replyEnd = "I would confirm the date first, then order."

    private func transcript(_ i: Int) -> String {
        let reply = """
        Here is where **\(subject(i).lowercased())** stands:

        - The plan from last week still holds.
        - Two quotes are in, and the second one is lower.
        - The only open question is the date.

        \(Self.replyEnd)
        """
        return Self.json(["conversation_id": id(i), "next_cursor": "0:900", "turns": [
            ["role": "user", "text": question(i), "turn_key": "sess-\(run)-\(i):0"],
            ["role": "assistant", "text": reply, "turn_key": "sess-\(run)-\(i):300"],
        ]])
    }

    // MARK: - The socket

    private static func err(_ what: String) -> NSError {
        NSError(domain: "SlowBridgeStub", code: Int(errno),
                userInfo: [NSLocalizedDescriptionKey: "\(what) failed: \(errno)"])
    }

    private static func json(_ body: [String: Any]) -> String {
        (try? JSONSerialization.data(withJSONObject: body)).map { String(decoding: $0, as: UTF8.self) } ?? "{}"
    }

    private func serve(_ conn: Int32) {
        var buf = [UInt8](repeating: 0, count: 64 * 1024)
        let n = recv(conn, &buf, buf.count, 0)
        guard n > 0 else { return }
        let request = String(decoding: buf[0..<n], as: UTF8.self)
        let words = request.prefix { $0 != "\r\n" }.split(separator: " ").map(String.init)
        guard words.count > 1, let url = URLComponents(string: words[1]) else { return }
        let isHead = words[0] == "HEAD"
        func text(_ name: String) -> String? { url.queryItems?.first { $0.name == name }?.value }
        if url.path.hasPrefix("/jesse/conversations") { lock.withLock { asked.append(words[1]) } }
        Thread.sleep(forTimeInterval: delay)
        let head = "Content-Type: application/json\r\nETag: \"\(run)\"\r\nConnection: close\r\n"
        var hasBegun = false
        while text("before") != nil, holdsOlderPages {
            // No length, since it is not known yet: the answer ends where the connection does.
            guard write(hasBegun ? " " : "HTTP/1.1 200 OK\r\n\(head)\r\n ", to: conn) else { return }
            hasBegun = true
            olderPages.withLock {
                if olderPagesHeld { _ = olderPages.wait(until: Date().addingTimeInterval(1)) }
            }
        }

        var status = "200 OK"
        let body: String
        if url.path == "/jesse/conversations" {
            let offset = text("offset").flatMap { Int($0) } ?? 0
            if drop.contains(offset == 0 ? .firstPage : .laterPages) { return }
            if request.contains("\"\(run)\"") {
                status = "304 Not Modified"
                body = ""
            } else {
                body = isHead ? "" : list(offset: offset, limit: text("limit").flatMap { Int($0) } ?? count,
                                          since: text("changes_since"))
            }
        } else if url.path.hasSuffix("/transcript") {
            if drop.contains(.transcripts) { return }
            guard let i = (0..<count).first(where: { url.path.contains(id($0)) }) else { return }
            if drop.contains(.olderPages), text("before") != nil { return }
            if isCurrent, i == 0, let last = text("last").flatMap({ Int($0) }) {
                body = longTranscript(last: last, before: text("before"))
            } else {
                body = isCurrent && i == 0
                    ? Self.json(["conversation_id": id(0), "next_cursor": "0:\(Self.longTurns)", "turns": []])
                    : transcript(i)
            }
        } else if url.path.hasPrefix("/jesse/models") {
            body = #"{"active":"opus","models":[]}"#
        } else {
            body = #"{"ok":true,"version":"0.999.0"}"#
        }
        if !hasBegun {
            guard write("HTTP/1.1 \(status)\r\n\(head)Content-Length: \(body.utf8.count)\r\n\r\n", to: conn)
            else { return }
        }
        _ = write(body, to: conn)
    }

    /// False when the app has given up on the connection.
    private func write(_ text: String, to conn: Int32) -> Bool {
        let bytes = Array(text.utf8)
        var sent = 0
        while sent < bytes.count {
            let wrote = bytes.withUnsafeBytes {
                send(conn, $0.baseAddress!.advanced(by: sent), bytes.count - sent, 0)
            }
            if wrote <= 0 { return false }
            sent += wrote
        }
        return true
    }
}
