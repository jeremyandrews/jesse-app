import XCTest
import UserNotifications
@testable import Jesse
import JesseCore
import JesseNetworking
import JesseTodayDisplay

/// RM4: a reminder button pressed on a delivered notification, handed to the app's REAL
/// notification-center delegate as the system hands it over — a `UNNotificationResponse` for
/// the bridge's own payload — and followed to the bridge client: the right id, the right
/// minutes. Twice: to the running app's delegate (the one the test host installed at launch),
/// and to a fresh one, which is what a press that cold launches the app in the background
/// meets. The press is caught at `AppDelegate.pressReminder`, the seam in front of
/// `ReminderActionHandler`.
@MainActor
final class ReminderNotificationPressTests: XCTestCase {

    private let payload: [AnyHashable: Any] = [
        "aps": ["alert": ["title": "Reminder", "body": "start the pancakes"],
                "sound": "default", "interruption-level": "time-sensitive",
                "category": "JESSE_REMINDER", "badge": 1] as [String: Any],
        "reminder_id": "r7k2m9",
    ]

    private var saved: ((ReminderAction) async -> Void)?
    private var pressed: [ReminderAction] = []

    override func setUp() async throws {
        try await super.setUp()
        saved = AppDelegate.pressReminder
        pressed = []
        AppDelegate.pressReminder = { [weak self] action in self?.pressed.append(action) }
    }

    override func tearDown() async throws {
        if let saved { AppDelegate.pressReminder = saved }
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
    }

    func testASnoozePressWithTheAppRunningReachesTheBridgeClient() async throws {
        let running = try XCTUnwrap(UNUserNotificationCenter.current().delegate as? AppDelegate,
                                    "the test host installed the app's delegate at launch")
        try await respond(running, action: ReminderNotification.snoozeActionIdentifier)
        XCTAssertEqual(pressed, [.snooze(reminderId: "r7k2m9", minutes: 10)])
    }

    func testASnoozePressThatColdLaunchesTheAppReachesTheBridgeClient() async throws {
        try await respond(AppDelegate(), action: ReminderNotification.snoozeActionIdentifier)
        XCTAssertEqual(pressed, [.snooze(reminderId: "r7k2m9", minutes: 10)])
    }

    func testADonePressReachesTheBridgeClient() async throws {
        try await respond(AppDelegate(), action: ReminderNotification.doneActionIdentifier)
        XCTAssertEqual(pressed, [.done(reminderId: "r7k2m9")])
    }

    /// The body: no press, and the app opens on that reminder in All reminders.
    func testTappingTheBodyOpensTheAppOnThatReminder() async throws {
        let model = RootTabView.remindersModel
        model.presentsList = false
        model.focusedReminderId = nil
        try await respond(AppDelegate(), action: UNNotificationDefaultActionIdentifier)
        // The open hops to the main actor after the completion handler.
        for _ in 0..<50 where !model.presentsList { await Task.yield() }
        XCTAssertTrue(pressed.isEmpty)
        XCTAssertEqual(model.focusedReminderId, "r7k2m9")
        XCTAssertTrue(model.presentsList)
        model.presentsList = false
        model.focusedReminderId = nil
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
