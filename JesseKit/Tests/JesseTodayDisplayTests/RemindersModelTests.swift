import XCTest
@testable import JesseTodayDisplay
import JesseCore
import JesseNetworking

// RM4: the Reminders list both apps share. Needs attention (what it lists, in what order, and
// that it is empty when nothing waits), the row buttons (they reach the bridge with the right
// id and snooze, and the row goes), and what an unreachable bridge does on each app: the
// iPhone queues the press for the replayer, the Mac retries once and says so.

@MainActor
final class RemindersModelTests: XCTestCase {

    typealias FakeStore = IntentReplayerTests.FakeStore
    typealias ReplayClient = IntentReplayerTests.ReplayClient

    /// The bridge's reminder routes, scripted; the list is whatever `list` holds at the call.
    final class FakeBridge: ReminderManaging, @unchecked Sendable {
        var list: [ReminderListItem] = []
        var reachable = true
        private(set) var done: [String] = []
        private(set) var snoozed: [(id: String, minutes: Int)] = []
        private(set) var snoozedUntil: [(id: String, until: Date)] = []
        private(set) var cancelled: [String] = []
        /// What a press does to `list` once the bridge has it.
        var onPress: (@Sendable (FakeBridge, String) -> Void)?

        func listReminders() async throws -> [ReminderListItem] {
            guard reachable else { throw JesseError.cannotConnect("laptop") }
            return list
        }
        func reminderDone(id: String) async throws -> ReminderActionResult {
            try reply(id) { done.append(id) }
        }
        func reminderSnooze(id: String, minutes: Int) async throws -> ReminderActionResult {
            try reply(id) { snoozed.append((id, minutes)) }
        }
        func reminderSnooze(id: String, until: Date) async throws -> ReminderActionResult {
            try reply(id) { snoozedUntil.append((id, until)) }
        }
        func reminderCancel(id: String) async throws -> ReminderActionResult {
            try reply(id) { cancelled.append(id) }
        }
        private func reply(_ id: String, _ record: () -> Void) throws -> ReminderActionResult {
            guard reachable else { throw JesseError.cannotConnect("laptop") }
            record()
            onPress?(self, id)
            return .applied
        }
    }

    /// Tuesday 8 December 2026, 11:00 UTC (12:00 in Rome).
    nonisolated static let now = Date(timeIntervalSince1970: 1_796_727_600)

    nonisolated static func fired(_ id: String, _ text: String, minutesAgo: Double) -> ReminderListItem {
        ReminderListItem(id: id, text: text, state: "fired", localTime: "09:00", zone: "Europe/Rome",
                         lastFiredAt: now.addingTimeInterval(-minutesAgo * 60),
                         closedAt: now.addingTimeInterval(-minutesAgo * 60), firedCount: 1,
                         needsAttention: true, group: .attention)
    }

    nonisolated static func upcoming(_ id: String, _ text: String, hours: Double,
                         recurrence: ReminderRecurrence? = nil) -> ReminderListItem {
        ReminderListItem(id: id, text: text, state: "active", localTime: "08:00", zone: "Europe/Rome",
                         recurrence: recurrence, nextFireUTC: now.addingTimeInterval(hours * 3600),
                         needsAttention: false, group: .upcoming)
    }

    nonisolated static func recent(_ id: String, _ state: String, daysAgo: Double) -> ReminderListItem {
        ReminderListItem(id: id, text: id, state: state, zone: "Europe/Rome",
                         closedAt: now.addingTimeInterval(-daysAgo * 86_400),
                         needsAttention: false, group: .recent)
    }

    private func iPhoneModel(_ bridge: FakeBridge, _ store: FakeStore) -> RemindersModel {
        RemindersModel(client: { bridge }, undelivered: .queue({ store }), now: { Self.now })
    }

    private func macModel(_ bridge: FakeBridge) -> RemindersModel {
        RemindersModel(client: { bridge },
                       undelivered: .retryOnce(after: .seconds(5), sleep: { _ in }),
                       now: { Self.now })
    }

    // MARK: - Needs attention

    func testNeedsAttentionListsEveryFiredReminderNewestFirst() async {
        let bridge = FakeBridge()
        bridge.list = [Self.fired("old", "water the plants", minutesAgo: 300),
                       Self.upcoming("next", "dentist", hours: 3),
                       Self.fired("new", "start the pancakes", minutesAgo: 5),
                       Self.fired("mid", "call the plumber", minutesAgo: 60)]
        let model = iPhoneModel(bridge, FakeStore())
        await model.load()
        XCTAssertEqual(model.needsAttention.map(\.id), ["new", "mid", "old"])
        XCTAssertEqual(model.attentionCount, 3)
    }

    func testNeedsAttentionIsEmptyWhenNothingWaits() async {
        let bridge = FakeBridge()
        bridge.list = [Self.upcoming("next", "dentist", hours: 3),
                       Self.recent("gone", "done", daysAgo: 1)]
        let model = iPhoneModel(bridge, FakeStore())
        await model.load()
        XCTAssertTrue(model.needsAttention.isEmpty)
        XCTAssertEqual(model.attentionCount, 0)
    }

    func testAllRemindersGroupsUpcomingSoonestFirstAndRecentWithinThirtyDays() async {
        let bridge = FakeBridge()
        bridge.list = [Self.upcoming("later", "b", hours: 30, recurrence: .init(kind: "daily")),
                       Self.upcoming("soon", "a", hours: 1),
                       Self.recent("yesterday", "done", daysAgo: 1),
                       Self.recent("lastweek", "cancelled", daysAgo: 7),
                       Self.recent("ancient", "missed", daysAgo: 45)]
        let model = iPhoneModel(bridge, FakeStore())
        await model.load()
        XCTAssertEqual(model.upcoming.map(\.id), ["soon", "later"])
        XCTAssertEqual(model.recent.map(\.id), ["yesterday", "lastweek"])
    }

    /// An unreachable bridge leaves the last list on screen.
    func testAFailedRefreshKeepsTheList() async {
        let bridge = FakeBridge()
        bridge.list = [Self.fired("a", "x", minutesAgo: 1)]
        let model = iPhoneModel(bridge, FakeStore())
        await model.load()
        bridge.reachable = false
        await model.load()
        XCTAssertEqual(model.needsAttention.map(\.id), ["a"])
    }

    // MARK: - The buttons

    func testDoneFromARowCallsTheBridgeAndTheRowGoes() async {
        let bridge = FakeBridge()
        bridge.list = [Self.fired("rabc", "start the pancakes", minutesAgo: 5)]
        bridge.onPress = { bridge, id in
            bridge.list = [Self.recent(id, "done", daysAgo: 0)]
        }
        let model = iPhoneModel(bridge, FakeStore())
        await model.load()
        await model.done(model.needsAttention[0])
        XCTAssertEqual(bridge.done, ["rabc"])
        XCTAssertTrue(model.needsAttention.isEmpty)
        XCTAssertEqual(model.recent.map(\.id), ["rabc"])
        XCTAssertNil(model.notice)
    }

    func testSnoozeFromARowSendsTheChosenSnoozeAndTheRowGoes() async throws {
        let bridge = FakeBridge()
        bridge.list = [Self.fired("r1", "a", minutesAgo: 1), Self.fired("r2", "b", minutesAgo: 2),
                       Self.fired("r3", "c", minutesAgo: 3)]
        bridge.onPress = { bridge, id in bridge.list.removeAll { $0.id == id } }
        let model = iPhoneModel(bridge, FakeStore())
        await model.load()

        await model.snooze(try XCTUnwrap(model.needsAttention.first { $0.id == "r1" }), .tenMinutes)
        await model.snooze(try XCTUnwrap(model.needsAttention.first { $0.id == "r2" }), .oneHour)
        await model.snooze(try XCTUnwrap(model.needsAttention.first { $0.id == "r3" }), .tomorrowMorning)

        XCTAssertEqual(bridge.snoozed.map(\.id), ["r1", "r2"])
        XCTAssertEqual(bridge.snoozed.map(\.minutes), [10, 60])
        XCTAssertEqual(bridge.snoozedUntil.map(\.id), ["r3"])
        // 09:00 on Wednesday 9 December in Rome is 08:00 UTC.
        XCTAssertEqual(bridge.snoozedUntil.first?.until, Date(timeIntervalSince1970: 1_796_803_200))
        XCTAssertTrue(model.needsAttention.isEmpty)
    }

    /// "Tomorrow" is the reminder's tomorrow: at 23:30 UTC it is already Wednesday in Rome, so
    /// "tomorrow 09:00" there is Thursday's.
    func testTomorrowMorningIsReadOnTheRemindersOwnClock() throws {
        let lateTuesdayUTC = Date(timeIntervalSince1970: 1_796_772_600) // 2026-12-08T23:30:00Z
        let rome = try XCTUnwrap(TimeZone(identifier: "Europe/Rome"))
        let target = ReminderSnoozeChoice.tomorrowMorning(after: lateTuesdayUTC, in: rome)
        XCTAssertEqual(target, Date(timeIntervalSince1970: 1_796_889_600)) // 2026-12-10T08:00:00Z
    }

    func testCancelFromARowCallsTheBridgeAndTheRowGoes() async {
        let bridge = FakeBridge()
        bridge.list = [Self.upcoming("rdaily", "take the pills", hours: 2, recurrence: .init(kind: "daily"))]
        bridge.onPress = { bridge, id in bridge.list = [Self.recent(id, "cancelled", daysAgo: 0)] }
        let model = macModel(bridge)
        await model.load()
        await model.cancel(model.upcoming[0])
        XCTAssertEqual(bridge.cancelled, ["rdaily"])
        XCTAssertTrue(model.upcoming.isEmpty)
    }

    // MARK: - Offline

    /// The iPhone: a press the bridge cannot take goes on the existing offline capture queue,
    /// the row leaves Needs attention, and the existing replayer sends it when the bridge is
    /// back — with the snooze the person chose.
    func testAnOfflinePressOnTheIPhoneQueuesAndReplays() async {
        let bridge = FakeBridge()
        bridge.list = [Self.fired("r1", "start the pancakes", minutesAgo: 5),
                       Self.fired("r2", "call the plumber", minutesAgo: 9)]
        let store = FakeStore()
        let model = iPhoneModel(bridge, store)
        await model.load()

        bridge.reachable = false
        await model.snooze(model.needsAttention[0], .oneHour)
        await model.done(model.needsAttention[0])
        XCTAssertEqual(store.records.map(\.kind), [.reminderSnooze, .reminderDone])
        XCTAssertEqual(store.records.map(\.payload.reminderId), ["r1", "r2"])
        XCTAssertEqual(store.records.first?.payload.minutes, 60)
        XCTAssertTrue(model.needsAttention.isEmpty, "a queued press takes the row off at once")
        XCTAssertNotNil(model.notice)

        // A refresh while still waiting does not bring them back.
        bridge.reachable = true
        await model.load()
        XCTAssertTrue(model.needsAttention.isEmpty)

        let client = ReplayClient()
        let replayer = IntentReplayer(
            store: store,
            day: TodayDashboardModel(makeClient: { client }, now: { Self.now }),
            makeClient: { client },
            reminders: { bridge },
            now: { Self.now })
        _ = await replayer.replayAll()
        XCTAssertEqual(bridge.snoozed.map(\.id), ["r1"])
        XCTAssertEqual(bridge.snoozed.map(\.minutes), [60])
        XCTAssertEqual(bridge.done, ["r2"])
    }

    /// "Tomorrow 09:00" pressed offline still means tomorrow 09:00 when it is replayed.
    func testAnOfflineSnoozeToTomorrowReplaysToTheSameInstant() async {
        let bridge = FakeBridge()
        bridge.list = [Self.fired("r1", "start the pancakes", minutesAgo: 5)]
        let store = FakeStore()
        let model = iPhoneModel(bridge, store)
        await model.load()
        bridge.reachable = false
        await model.snooze(model.needsAttention[0], .tomorrowMorning)
        let expected = Date(timeIntervalSince1970: 1_796_803_200)
        XCTAssertEqual(store.records.first?.payload.snoozeUntil, expected)

        bridge.reachable = true
        let client = ReplayClient()
        let replayer = IntentReplayer(
            store: store,
            day: TodayDashboardModel(makeClient: { client }, now: { Self.now }),
            makeClient: { client },
            reminders: { bridge },
            now: { Self.now.addingTimeInterval(3600) })
        _ = await replayer.replayAll()
        XCTAssertEqual(bridge.snoozedUntil.map(\.until), [expected])
        XCTAssertTrue(bridge.snoozed.isEmpty)
    }

    /// The Mac (no queue, RM2's rule): retried once, then the row comes back and the list says
    /// the press did not go through.
    func testAnOfflinePressOnTheMacIsRetriedOnceThenReported() async {
        let bridge = FakeBridge()
        bridge.list = [Self.fired("r1", "start the pancakes", minutesAgo: 5)]
        let model = macModel(bridge)
        await model.load()
        bridge.reachable = false
        await model.done(model.needsAttention[0])
        XCTAssertTrue(bridge.done.isEmpty)
        XCTAssertEqual(model.needsAttention.map(\.id), ["r1"], "the row is back: nothing changed")
        XCTAssertNotNil(model.notice)
    }

    func testAnOfflineCancelIsNotQueuedAndSaysSo() async {
        let bridge = FakeBridge()
        bridge.list = [Self.upcoming("r1", "dentist", hours: 3)]
        let store = FakeStore()
        let model = iPhoneModel(bridge, store)
        await model.load()
        bridge.reachable = false
        await model.cancel(model.upcoming[0])
        XCTAssertTrue(store.records.isEmpty)
        XCTAssertEqual(model.upcoming.map(\.id), ["r1"])
        XCTAssertNotNil(model.notice)
    }

    // MARK: - The words

    func testRowDetail() {
        XCTAssertEqual(ReminderRowText.detail(Self.fired("a", "x", minutesAgo: 180)), "Fired Tue 8 Dec 09:00")
        XCTAssertEqual(ReminderRowText.detail(Self.upcoming("b", "y", hours: 21, recurrence: .init(kind: "daily"))),
                       "Next Wed 9 Dec 09:00 · Every day")
        XCTAssertEqual(ReminderRowText.detail(Self.recent("c", "cancelled", daysAgo: 0)), "Cancelled · Tue 8 Dec 12:00")
    }
}
