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

    enum Call { case firstPage, laterPages, transcripts }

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
        i < Self.subjects.count ? subject(i) : "\(subject(i)), part \(i / Self.subjects.count + 1)"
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

    private func list(offset: Int, limit: Int) -> String {
        let rows = offset..<min(count, offset + limit)
        lock.withLock { servedRows.formUnion(rows) }
        let chats: [[String: Any]] = rows.map { i in
            let ms = Int(date(i).timeIntervalSince1970 * 1000)
            return ["conversation_id": id(i), "session_id": "sess-\(run)-\(i)",
                    "session_ids": ["sess-\(run)-\(i)"], "last_modified": ms / 1000,
                    "first_message": question(i), "title": title(i),
                    "favorite": i % 25 == 4, "favorite_updated_ms": i % 25 == 4 ? ms : 0,
                    "archived": false, "archived_updated_ms": 0,
                    "last_reply_ms": ms, "read_through_ms": i == 1 ? 0 : ms,
                    "read_updated_ms": i == 1 ? 0 : ms, "registered_ms": ms]
        }
        return Self.json(["conversations": chats, "deleted": [], "total": count,
                          "has_more": rows.upperBound < count])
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
        Thread.sleep(forTimeInterval: 1)

        var status = "200 OK"
        let body: String
        if url.path == "/jesse/conversations" {
            func number(_ name: String) -> Int? {
                url.queryItems?.first { $0.name == name }?.value.flatMap(Int.init)
            }
            let offset = number("offset") ?? 0
            if drop.contains(offset == 0 ? .firstPage : .laterPages) { return }
            if request.contains("\"\(run)\"") {
                status = "304 Not Modified"
                body = ""
            } else {
                body = isHead ? "" : list(offset: offset, limit: number("limit") ?? count)
            }
        } else if url.path.hasSuffix("/transcript") {
            if drop.contains(.transcripts) { return }
            guard let i = (0..<count).first(where: { url.path.contains(id($0)) }) else { return }
            body = transcript(i)
        } else if url.path.hasPrefix("/jesse/models") {
            body = #"{"active":"opus","models":[]}"#
        } else {
            body = #"{"ok":true,"version":"0.999.0"}"#
        }
        let bytes = Array(("HTTP/1.1 \(status)\r\nContent-Type: application/json\r\nETag: \"\(run)\"\r\n"
            + "Content-Length: \(body.utf8.count)\r\nConnection: close\r\n\r\n" + body).utf8)
        var sent = 0
        while sent < bytes.count {
            let wrote = bytes.withUnsafeBytes {
                send(conn, $0.baseAddress!.advanced(by: sent), bytes.count - sent, 0)
            }
            if wrote <= 0 { return }
            sent += wrote
        }
    }
}
