import XCTest
import UserNotifications
@testable import Jesse_Mac
import JesseNetworking
import JesseTodayDisplay

/// RM4: a reminder button pressed on a delivered notification, handed to the Mac's notification
/// delegate as the system hands it over — a real `UNNotificationResponse` for the bridge's own
/// payload, delivered on a background queue as the system delivers it — and followed to the
/// press: the right id, the right minutes. Once to a delegate already installed in a running
/// app, once to one installed the way a cold launch installs it, before launch finishes.
@MainActor
final class MacReminderNotificationPressTests: XCTestCase {

    private let payload: [AnyHashable: Any] = [
        "aps": ["alert": ["title": "Reminder", "body": "start the pancakes"],
                "sound": "default", "interruption-level": "time-sensitive",
                "category": "JESSE_REMINDER"] as [String: Any],
        "reminder_id": "r7k2m9",
    ]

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
    }

    func testASnoozePressWithTheAppRunningReachesTheBridgeClient() async throws {
        var handled: [ReminderAction] = []
        let delegate = MacNotificationDelegate(handle: { handled.append($0) }, activate: {})
        delegate.install(on: MacReminderNotificationTests.FakeCenter())
        try await deliver(ReminderNotification.snoozeActionIdentifier, to: delegate)
        XCTAssertEqual(handled, [.snooze(reminderId: "r7k2m9", minutes: 10)])
    }

    /// A cold launch: a fresh delegate, installed on a fresh center, gets the response
    /// before anything else in the app has run.
    func testASnoozePressThatColdLaunchesTheAppReachesTheBridgeClient() async throws {
        var handled: [ReminderAction] = []
        var activations = 0
        let center = MacReminderNotificationTests.FakeCenter()
        let delegate = MacNotificationDelegate(handle: { handled.append($0) },
                                               activate: { activations += 1 })
        delegate.install(on: center)
        let installed = try XCTUnwrap(center.delegate as? MacNotificationDelegate)
        try await deliver(ReminderNotification.snoozeActionIdentifier, to: installed)
        XCTAssertEqual(handled, [.snooze(reminderId: "r7k2m9", minutes: 10)])
        XCTAssertEqual(activations, 0, "a press does not bring the app forward")
    }

    func testADonePressReachesTheBridgeClient() async throws {
        var handled: [ReminderAction] = []
        let delegate = MacNotificationDelegate(handle: { handled.append($0) }, activate: {})
        try await deliver(ReminderNotification.doneActionIdentifier, to: delegate)
        XCTAssertEqual(handled, [.done(reminderId: "r7k2m9")])
    }

    /// The body: no press, the app comes forward, on that reminder in All reminders.
    func testTappingTheBodyOpensTheAppOnThatReminder() async throws {
        var handled: [ReminderAction] = []
        var activations = 0
        let model = MacNotificationDelegate.reminders
        model.presentsList = false
        model.focusedReminderId = nil
        let delegate = MacNotificationDelegate(handle: { handled.append($0) },
                                               activate: { activations += 1 })
        try await deliver(UNNotificationDefaultActionIdentifier, to: delegate)
        for _ in 0..<50 where !model.presentsList { await Task.yield() }
        XCTAssertTrue(handled.isEmpty)
        XCTAssertEqual(activations, 1)
        XCTAssertEqual(model.focusedReminderId, "r7k2m9")
        XCTAssertTrue(model.presentsList)
        model.presentsList = false
        model.focusedReminderId = nil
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
