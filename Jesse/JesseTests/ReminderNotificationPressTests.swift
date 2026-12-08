import XCTest
import UserNotifications
@testable import Jesse
import JesseCore
import JesseNetworking
import JesseTodayDisplay

/// RM4: a reminder button pressed on a delivered notification, handed to the app's REAL
/// notification-center delegate as the system hands it over — a `UNNotificationResponse` for
/// the bridge's own payload — and followed all the way to the wire: the production delegate,
/// the production `ReminderActionHandler.shared`, the production `JesseBridgeClient` built
/// from the stored pairing, and a scratch transport that records the request. Twice: to the
/// running app's delegate (the one the test host installed at launch), and to a fresh one,
/// which is what a press that cold launches the app in the background meets. Nothing on the
/// path is stubbed but the Keychain read (the pairing) and the transport under the client.
@MainActor
final class ReminderNotificationPressTests: XCTestCase {

    private let payload: [AnyHashable: Any] = [
        "aps": ["alert": ["title": "Reminder", "body": "start the pancakes"],
                "sound": "default", "interruption-level": "time-sensitive",
                "category": "JESSE_REMINDER", "badge": 1] as [String: Any],
        "reminder_id": "r7k2m9",
    ]

    private var savedSession: URLSession?

    override func setUp() async throws {
        try await super.setUp()
        PressStubURLProtocol.reset()
        savedSession = ReminderTransport.session
        let config = URLSessionConfiguration.ephemeral
        config.protocolClasses = [PressStubURLProtocol.self]
        ReminderTransport.session = URLSession(configuration: config)
    }

    /// The pairing, as the Keychain holds it: the one stub on the read side. Only for a
    /// press: a body tap needs none, and it puts the Reminders sheet on the running app's
    /// screen, whose own reachability probe would otherwise go to this made-up host on the
    /// production session and leave the app-wide state "unreachable" for later tests.
    private func pair() {
        ConfigStore.copyItem = { query, result in
            let q = query as NSDictionary
            let values = ["host": "studio", "port": "8765", "token": "press-token"]
            guard let account = q[kSecAttrAccount as String] as? String,
                  let value = values[account] else { return errSecItemNotFound }
            result?.pointee = Data(value.utf8) as CFData
            return errSecSuccess
        }
    }

    override func tearDown() async throws {
        if let savedSession { ReminderTransport.session = savedSession }
        ConfigStore.copyItem = SecItemCopyMatching
        try await super.tearDown()
    }

    private func respond(_ delegate: any UNUserNotificationCenterDelegate, action: String) async throws {
        let response = try XCTUnwrap(NotificationResponseFactory.response(
            action: action, category: "JESSE_REMINDER", userInfo: payload))
        let completed = expectation(description: "completion handler")
        delegate.userNotificationCenter?(UNUserNotificationCenter.current(), didReceive: response) {
            completed.fulfill()
        }
        await fulfillment(of: [completed], timeout: 5)
        await settle(paired: action != UNNotificationDefaultActionIdentifier)
    }

    /// The list refresh the delegate starts after a press or a tap, waited for: it runs past
    /// the completion handler, and left running it would end after `tearDown` on the
    /// production transport, fail, and tell the app-wide reachability state the bridge is
    /// down for every test that follows.
    /// Unpaired (the body tap), the refresh ends without a request, so only its end is
    /// waited for, after the hop that starts it.
    private func settle(paired: Bool) async {
        let model = RootTabView.remindersModel
        for _ in 0..<20 { await Task.yield() }
        for _ in 0..<500 {
            let refreshed = !paired
                || PressStubURLProtocol.recorded.contains { $0.request.httpMethod == "GET" }
            if refreshed && !model.isLoading { return }
            try? await Task.sleep(for: .milliseconds(10))
        }
        XCTFail("the list refresh after the response never finished")
    }

    /// The one request the press put on the wire.
    private func sentPress() throws -> (request: URLRequest, body: [String: Any]?) {
        let presses = PressStubURLProtocol.recorded.filter { $0.request.httpMethod == "POST" }
        XCTAssertEqual(presses.count, 1, "\(presses.map { $0.request.url?.path ?? "" })")
        let sent = try XCTUnwrap(presses.first)
        XCTAssertEqual(sent.request.url?.host, "studio")
        XCTAssertEqual(sent.request.url?.port, 8765)
        XCTAssertEqual(sent.request.value(forHTTPHeaderField: "Authorization"), "Bearer press-token")
        let body = sent.body.flatMap { try? JSONSerialization.jsonObject(with: $0) as? [String: Any] }
        return (sent.request, body)
    }

    func testASnoozePressWithTheAppRunningReachesTheBridge() async throws {
        pair()
        let running = try XCTUnwrap(UNUserNotificationCenter.current().delegate as? AppDelegate,
                                    "the test host installed the app's delegate at launch")
        try await respond(running, action: ReminderNotification.snoozeActionIdentifier)
        let sent = try sentPress()
        XCTAssertEqual(sent.request.url?.path, "/jesse/reminders/r7k2m9/snooze")
        XCTAssertEqual(sent.body?["minutes"] as? Int, 10)
    }

    /// A press that cold launches the app: a fresh delegate, with nothing installed on the
    /// center, goes through the same launch step `didFinishLaunching` runs, and the response
    /// is handed to whatever that step installed.
    func testASnoozePressThatColdLaunchesTheAppReachesTheBridge() async throws {
        pair()
        let center = UNUserNotificationCenter.current()
        let running = center.delegate
        defer { center.delegate = running }
        center.delegate = nil
        let launched = AppDelegate()
        launched.installNotificationHandling()
        let installed = try XCTUnwrap(center.delegate as? AppDelegate, "launch installs the delegate")
        XCTAssertTrue(installed === launched)
        try await respond(installed, action: ReminderNotification.snoozeActionIdentifier)
        let sent = try sentPress()
        XCTAssertEqual(sent.request.url?.path, "/jesse/reminders/r7k2m9/snooze")
        XCTAssertEqual(sent.body?["minutes"] as? Int, 10)
    }

    func testADonePressReachesTheBridge() async throws {
        pair()
        try await respond(AppDelegate(), action: ReminderNotification.doneActionIdentifier)
        let sent = try sentPress()
        XCTAssertEqual(sent.request.url?.path, "/jesse/reminders/r7k2m9/done")
    }

    /// The body: no press, and the app opens on that reminder's detail view.
    func testTappingTheBodyOpensTheAppOnThatReminder() async throws {
        let model = RootTabView.remindersModel
        model.presentsList = false
        model.focusedReminderId = nil
        model.detailPath = []
        try await respond(AppDelegate(), action: UNNotificationDefaultActionIdentifier)
        // The open hops to the main actor after the completion handler.
        for _ in 0..<50 where !model.presentsList { await Task.yield() }
        XCTAssertTrue(PressStubURLProtocol.recorded.allSatisfy { $0.request.httpMethod != "POST" },
                      "a body tap presses nothing")
        XCTAssertEqual(model.focusedReminderId, "r7k2m9")
        XCTAssertEqual(model.detailPath, ["r7k2m9"])
        XCTAssertTrue(model.presentsList)
        model.presentsList = false
        model.focusedReminderId = nil
        model.detailPath = []
    }
}

/// The scratch transport under the real client: records every request and answers `200`.
final class PressStubURLProtocol: URLProtocol {
    nonisolated(unsafe) private static var seen: [(request: URLRequest, body: Data?)] = []
    private static let lock = NSLock()

    /// Every request so far, read under the same lock the loading thread writes under.
    static var recorded: [(request: URLRequest, body: Data?)] {
        lock.lock(); defer { lock.unlock() }
        return seen
    }

    static func reset() {
        lock.lock(); defer { lock.unlock() }
        seen = []
    }

    override class func canInit(with request: URLRequest) -> Bool { true }
    override class func canonicalRequest(for request: URLRequest) -> URLRequest { request }

    override func startLoading() {
        Self.lock.lock()
        Self.seen.append((request, Self.readBody(request)))
        Self.lock.unlock()
        let path = request.url?.path ?? ""
        let body = path == "/jesse/reminders" ? #"{"reminders":[]}"# : #"{"reminder":{}}"#
        let response = HTTPURLResponse(url: request.url!, statusCode: 200, httpVersion: "HTTP/1.1",
                                       headerFields: ["Content-Type": "application/json"])!
        client?.urlProtocol(self, didReceive: response, cacheStoragePolicy: .notAllowed)
        client?.urlProtocol(self, didLoad: Data(body.utf8))
        client?.urlProtocolDidFinishLoading(self)
    }

    override func stopLoading() {}

    private static func readBody(_ request: URLRequest) -> Data? {
        if let body = request.httpBody { return body }
        guard let stream = request.httpBodyStream else { return nil }
        stream.open()
        defer { stream.close() }
        var data = Data()
        var buffer = [UInt8](repeating: 0, count: 4096)
        while stream.hasBytesAvailable {
            let n = stream.read(&buffer, maxLength: buffer.count)
            if n <= 0 { break }
            data.append(buffer, count: n)
        }
        return data
    }
}

/// A `UNNotificationResponse` as the system builds one. The type has no public initializer,
/// so the test builds it the way the framework does, through its class factories.
enum NotificationResponseFactory {
    static func response(action: String, category: String,
                         userInfo: [AnyHashable: Any]) -> UNNotificationResponse? {
        let content = UNMutableNotificationContent()
        content.categoryIdentifier = category
        content.userInfo = userInfo
        let request = UNNotificationRequest(identifier: UUID().uuidString, content: content, trigger: nil)
        guard let noteClass: AnyObject = NSClassFromString("UNNotification"),
              let note = noteClass.perform(NSSelectorFromString("notificationWithRequest:date:"),
                                           with: request, with: Date())?
                .takeUnretainedValue() as? UNNotification,
              let responseClass: AnyObject = NSClassFromString("UNNotificationResponse"),
              let response = responseClass.perform(
                NSSelectorFromString("responseWithNotification:actionIdentifier:"),
                with: note, with: action)?.takeUnretainedValue() as? UNNotificationResponse
        else { return nil }
        return response
    }
}
