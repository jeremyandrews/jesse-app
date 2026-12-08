import XCTest
import UserNotifications
import AppKit
@testable import Jesse_Mac
import JesseNetworking
import JesseTodayDisplay

/// RM4: a reminder button pressed on a delivered notification, handed to the Mac's notification
/// delegate as the system hands it over — a real `UNNotificationResponse` for the bridge's own
/// payload, delivered on a background queue as the system delivers it — and followed all the
/// way to the wire: the production delegate (the one the app installed at launch, and one built
/// the way a cold launch builds and installs it), the production `MacNotificationDelegate.handler`,
/// the production `JesseBridgeClient` built from the pairing, and a scratch transport that
/// records the request. Nothing on the path is stubbed but the pairing and the transport.
@MainActor
final class MacReminderNotificationPressTests: XCTestCase {

    private let payload: [AnyHashable: Any] = [
        "aps": ["alert": ["title": "Reminder", "body": "start the pancakes"],
                "sound": "default", "interruption-level": "time-sensitive",
                "category": "JESSE_REMINDER"] as [String: Any],
        "reminder_id": "r7k2m9",
    ]

    private var savedSession: URLSession?
    private var savedConfig: (() -> JesseConfig)?

    override func setUp() async throws {
        try await super.setUp()
        MacPressStubURLProtocol.reset()
        savedSession = MacReminderTransport.session
        savedConfig = MacPushRegistrar.config
        let config = URLSessionConfiguration.ephemeral
        config.protocolClasses = [MacPressStubURLProtocol.self]
        MacReminderTransport.session = URLSession(configuration: config)
        MacPushRegistrar.config = { JesseConfig(host: "studio", port: 8765, token: "press-token") }
    }

    override func tearDown() async throws {
        if let savedSession { MacReminderTransport.session = savedSession }
        if let savedConfig { MacPushRegistrar.config = savedConfig }
        try await super.tearDown()
    }

    private func deliver(_ action: String, to delegate: MacNotificationDelegate) async throws {
        let response = try XCTUnwrap(MacNotificationResponseFactory.response(
            action: action, category: "JESSE_REMINDER", userInfo: payload))
        let completed = expectation(description: "completion handler")
        let box = MacTestDelegateBox(delegate)
        DispatchQueue.global().async {
            box.delegate.userNotificationCenter(UNUserNotificationCenter.current(),
                                                didReceive: response) { completed.fulfill() }
        }
        await fulfillment(of: [completed], timeout: 5)
        await settle()
    }

    /// The list refresh the delegate starts after a press or a tap, waited for: it runs past
    /// the completion handler, and left running it would end after `tearDown` on the
    /// production transport, fail, and tell the app-wide reachability state the bridge is
    /// down for every test that follows.
    private func settle() async {
        let model = MacNotificationDelegate.reminders
        for _ in 0..<500 {
            let refreshed = MacPressStubURLProtocol.recorded.contains { $0.request.httpMethod == "GET" }
            if refreshed && !model.isLoading { return }
            try? await Task.sleep(for: .milliseconds(10))
        }
        XCTFail("the list refresh after the response never finished")
    }

    /// The one request the press put on the wire.
    private func sentPress() throws -> (request: URLRequest, body: [String: Any]?) {
        let presses = MacPressStubURLProtocol.recorded.filter { $0.request.httpMethod == "POST" }
        XCTAssertEqual(presses.count, 1, "\(presses.map { $0.request.url?.path ?? "" })")
        let sent = try XCTUnwrap(presses.first)
        XCTAssertEqual(sent.request.url?.host, "studio")
        XCTAssertEqual(sent.request.url?.port, 8765)
        XCTAssertEqual(sent.request.value(forHTTPHeaderField: "Authorization"), "Bearer press-token")
        let body = sent.body.flatMap { try? JSONSerialization.jsonObject(with: $0) as? [String: Any] }
        return (sent.request, body)
    }

    /// The running app's delegate: the one `MacPushRegistrar` installed at launch.
    func testASnoozePressWithTheAppRunningReachesTheBridge() async throws {
        let running = try XCTUnwrap(UNUserNotificationCenter.current().delegate as? MacNotificationDelegate,
                                    "the app installed its delegate at launch")
        XCTAssertTrue(running === MacNotificationDelegate.shared)
        try await deliver(ReminderNotification.snoozeActionIdentifier, to: running)
        let sent = try sentPress()
        XCTAssertEqual(sent.request.url?.path, "/jesse/reminders/r7k2m9/snooze")
        XCTAssertEqual(sent.body?["minutes"] as? Int, 10)
    }

    /// A cold launch: a delegate built as the app builds it, installed on a fresh center the
    /// way `applicationWillFinishLaunching` installs it, gets the response before anything
    /// else in the app has run.
    func testASnoozePressThatColdLaunchesTheAppReachesTheBridge() async throws {
        let center = UNUserNotificationCenter.current()
        let running = center.delegate
        defer { center.delegate = running }
        center.delegate = nil
        // The app delegate's own launch step, as AppKit calls it before launch finishes.
        MacPushRegistrar().applicationWillFinishLaunching(
            Notification(name: NSApplication.willFinishLaunchingNotification))
        let installed = try XCTUnwrap(center.delegate as? MacNotificationDelegate,
                                      "launch installs the delegate")
        try await deliver(ReminderNotification.snoozeActionIdentifier, to: installed)
        let sent = try sentPress()
        XCTAssertEqual(sent.request.url?.path, "/jesse/reminders/r7k2m9/snooze")
        XCTAssertEqual(sent.body?["minutes"] as? Int, 10)
    }

    func testADonePressReachesTheBridge() async throws {
        try await deliver(ReminderNotification.doneActionIdentifier, to: MacNotificationDelegate.production())
        let sent = try sentPress()
        XCTAssertEqual(sent.request.url?.path, "/jesse/reminders/r7k2m9/done")
    }

    /// The body: no press, the app comes forward, on that reminder's detail view. (The
    /// activation is counted rather than performed: a test never brings an app forward.)
    func testTappingTheBodyOpensTheAppOnThatReminder() async throws {
        var handled: [ReminderAction] = []
        var activations = 0
        let model = MacNotificationDelegate.reminders
        model.presentsList = false
        model.focusedReminderId = nil
        model.detailPath = []
        let delegate = MacNotificationDelegate(handle: { handled.append($0) },
                                               activate: { activations += 1 })
        try await deliver(UNNotificationDefaultActionIdentifier, to: delegate)
        for _ in 0..<50 where !model.presentsList { await Task.yield() }
        XCTAssertTrue(handled.isEmpty)
        XCTAssertEqual(activations, 1)
        XCTAssertEqual(model.focusedReminderId, "r7k2m9")
        XCTAssertEqual(model.detailPath, ["r7k2m9"])
        XCTAssertTrue(model.presentsList)
        model.presentsList = false
        model.focusedReminderId = nil
        model.detailPath = []
    }
}

/// The scratch transport under the real client: records every request and answers `200`.
final class MacPressStubURLProtocol: URLProtocol {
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

/// Carries the delegate to the queue the system delivers on.
private struct MacTestDelegateBox: @unchecked Sendable {
    let delegate: MacNotificationDelegate
    init(_ delegate: MacNotificationDelegate) { self.delegate = delegate }
}

/// A `UNNotificationResponse` as the system builds one, through the framework's own class
/// factories (the type has no public initializer).
enum MacNotificationResponseFactory {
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
