import XCTest
@testable import JesseNetworking

// RM4: the app's Reminders list over the real `JesseBridgeClient`: the list's decode and
// grouping (the bridge's own `group`, and the same rule for an older bridge without it), the
// list's Cancel, and a snooze to an instant.
final class ReminderListWireTests: XCTestCase {

    /// The shape `GET /jesse/reminders` serves (`reminders::reminder_view`), one row a group.
    static let listJSON = #"""
    {"zone":"Europe/Rome","reminders":[
     {"id":"rfired1","text":"start the pancakes","state":"fired","local_time":"10:00","zone_mode":"profile","zone":"Europe/Rome","recurrence":null,"next_fire_local":null,"next_fire_utc":null,"next_fire_readable":null,"snoozed_until_utc":null,"fired_count":1,"last_fired_at":"2026-12-08T09:00:10Z","created_at":"2026-12-07T20:00:00Z","needs_attention":true,"group":"attention","last_fired_local":"2026-12-08T10:00+01:00","closed_at":"2026-12-08T09:00:10Z"},
     {"id":"rdaily1","text":"take the pills","state":"active","local_time":"09:30","zone_mode":"profile","zone":"Europe/Rome","recurrence":{"kind":"daily"},"next_fire_utc":"2026-12-09T08:30:00Z","snoozed_until_utc":null,"fired_count":4,"last_fired_at":"2026-12-08T08:30:05Z","created_at":"2026-12-01T20:00:00Z","needs_attention":false,"group":"upcoming","closed_at":null},
     {"id":"rdone1","text":"book the train","state":"done","local_time":"09:15","zone":"Europe/Rome","recurrence":null,"next_fire_utc":null,"fired_count":1,"last_fired_at":"2026-12-07T08:15:00Z","created_at":"2026-12-06T20:00:00Z","needs_attention":false,"group":"recent","closed_at":"2026-12-07T09:00:00Z"}
    ]}
    """#

    override func setUp() {
        super.setUp()
        ReminderStubURLProtocol.reply = nil
        ReminderStubURLProtocol.seen = []
    }

    private func client() -> JesseBridgeClient {
        let c = URLSessionConfiguration.ephemeral
        c.protocolClasses = [ReminderStubURLProtocol.self]
        return JesseBridgeClient(config: JesseConfig(host: "laptop", port: 8765, token: "tok"),
                                 session: URLSession(configuration: c))
    }

    func testTheListDecodesEveryGroupAndItsFields() async throws {
        ReminderStubURLProtocol.reply = .init(status: 200, body: Self.listJSON)
        let list = try await client().listReminders()

        let sent = try XCTUnwrap(ReminderStubURLProtocol.seen.first)
        XCTAssertEqual(sent.request.httpMethod, "GET")
        XCTAssertEqual(sent.request.url?.path, "/jesse/reminders")
        XCTAssertEqual(sent.request.value(forHTTPHeaderField: "Authorization"), "Bearer tok")

        XCTAssertEqual(list.map(\.id), ["rfired1", "rdaily1", "rdone1"])
        XCTAssertEqual(list.map(\.group), [.attention, .upcoming, .recent])
        XCTAssertEqual(list[0].lastFiredAt, ReminderListItem.parseUTC("2026-12-08T09:00:10Z"))
        XCTAssertEqual(list[0].timeZone.identifier, "Europe/Rome")
        XCTAssertTrue(list[0].canSnooze && list[0].canMarkDone && !list[0].canCancel)
        XCTAssertEqual(list[1].recurrence?.summary, "Every day")
        XCTAssertEqual(list[1].nextFireUTC, ReminderListItem.parseUTC("2026-12-09T08:30:00Z"))
        XCTAssertTrue(list[1].canCancel && !list[1].canSnooze && !list[1].canMarkDone,
                      "an upcoming series offers Cancel only")
        XCTAssertFalse(list[2].canCancel || list[2].canSnooze || list[2].canMarkDone)
    }

    /// A bridge from before `group` and `needs_attention`: the same three groups, read from
    /// `state` alone.
    func testAnOlderBridgeWithoutGroupsStillGroups() throws {
        let old = #"""
        {"reminders":[{"id":"a","text":"x","state":"fired"},{"id":"b","text":"y","state":"active"},
                      {"id":"c","text":"z","state":"cancelled"},{"id":"d","text":"w","state":"missed"}]}
        """#
        let body = try JSONDecoder().decode(ReminderListBody.self, from: Data(old.utf8))
        XCTAssertEqual(body.reminders.map(\.group), [.attention, .upcoming, .recent, .recent])
    }

    func testCancelPostsToTheCancelRoute() async throws {
        ReminderStubURLProtocol.reply = .init(status: 200, body: #"{"reminder":{}}"#)
        let result = try await client().reminderCancel(id: "rdaily1")
        XCTAssertEqual(result, .applied)
        let sent = try XCTUnwrap(ReminderStubURLProtocol.seen.first)
        XCTAssertEqual(sent.request.httpMethod, "POST")
        XCTAssertEqual(sent.request.url?.path, "/jesse/reminders/rdaily1/cancel")
    }

    /// "Tomorrow 09:00" sends the instant, and the same instant in minutes for a bridge that
    /// predates `until`.
    func testSnoozeUntilSendsTheInstantAndItsMinutes() async throws {
        ReminderStubURLProtocol.reply = .init(status: 200, body: #"{"reminder":{}}"#)
        let until = Date().addingTimeInterval(25 * 3600).rounded()
        let result = try await client().reminderSnooze(id: "rfired1", until: until)
        XCTAssertEqual(result, .applied)
        let sent = try XCTUnwrap(ReminderStubURLProtocol.seen.first)
        XCTAssertEqual(sent.request.url?.path, "/jesse/reminders/rfired1/snooze")
        let obj = try XCTUnwrap(JSONSerialization.jsonObject(with: try XCTUnwrap(sent.body)) as? [String: Any])
        XCTAssertEqual(ReminderListItem.parseUTC(try XCTUnwrap(obj["until"] as? String)), until)
        let minutes = try XCTUnwrap(obj["minutes"] as? Int)
        XCTAssertTrue((1500...1501).contains(minutes), "\(minutes)")
    }

    func testRecurrenceSummaries() {
        XCTAssertEqual(ReminderRecurrence(kind: "weekdays").summary, "Weekdays")
        XCTAssertEqual(ReminderRecurrence(kind: "weekly", days: ["mon", "thu"]).summary, "Every Mon, Thu")
        XCTAssertEqual(ReminderRecurrence(kind: "monthly", day: 31).summary, "Monthly on day 31")
        XCTAssertEqual(ReminderRecurrence(kind: "every_n_days", n: 3).summary, "Every 3 days")
    }
}

private extension Date {
    /// Whole seconds: the wire carries no fraction.
    func rounded() -> Date { Date(timeIntervalSince1970: timeIntervalSince1970.rounded(.down)) }
}
