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
        /// Reminder ids whose presses fail as unreachable while others go through.
        var failing: Set<String> = []
        private(set) var done: [String] = []
        private(set) var snoozed: [(id: String, minutes: Int)] = []
        private(set) var snoozedUntil: [(id: String, until: Date)] = []
        private(set) var cancelled: [String] = []
        private(set) var notesAdded: [(id: String, text: String)] = []
        private(set) var notesDeleted: [(id: String, noteId: String)] = []
        private(set) var listCalls = 0
        /// What a press does to `list` once the bridge has it.
        var onPress: (@Sendable (FakeBridge, String) -> Void)?
        /// Held before a list request answers, with the list as it was when the request
        /// ARRIVED: a slow response that is older than the bridge by the time it lands.
        var listGate: Gate?

        func listReminders() async throws -> [ReminderListItem] {
            guard reachable else { throw JesseError.cannotConnect("laptop") }
            listCalls += 1
            let answer = list
            if let listGate { await listGate.wait() }
            return answer
        }
        func reminderAddNote(id: String, text: String) async throws -> ReminderActionResult {
            try reply(id) { notesAdded.append((id, text)) }
        }
        func reminderDeleteNote(id: String, noteId: String) async throws -> ReminderActionResult {
            try reply(id) { notesDeleted.append((id, noteId)) }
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
            guard reachable, !failing.contains(id) else { throw JesseError.cannotConnect("laptop") }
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

    /// Cancel follows the same offline rule as Done and Snooze: on the iPhone it is held on
    /// the queue (the row stays, the notice says it is saved) and the replayer sends it.
    func testAnOfflineCancelOnTheIPhoneIsQueuedAndReplays() async {
        let bridge = FakeBridge()
        bridge.list = [Self.upcoming("r1", "dentist", hours: 3)]
        let store = FakeStore()
        let model = iPhoneModel(bridge, store)
        await model.load()
        bridge.reachable = false
        await model.cancel(model.upcoming[0])
        XCTAssertEqual(store.records.map(\.kind), [.reminderCancel])
        XCTAssertEqual(store.records.first?.payload.reminderId, "r1")
        XCTAssertEqual(model.upcoming.map(\.id), ["r1"], "nothing changed on the bridge yet")
        XCTAssertNotNil(model.notice)

        bridge.reachable = true
        let client = ReplayClient()
        let replayer = IntentReplayer(
            store: store,
            day: TodayDashboardModel(makeClient: { client }, now: { Self.now }),
            makeClient: { client },
            reminders: { bridge },
            now: { Self.now })
        _ = await replayer.replayAll()
        XCTAssertEqual(bridge.cancelled, ["r1"])
    }

    /// And on the Mac it is retried once, like Done and Snooze, before the list says so.
    func testAnOfflineCancelOnTheMacIsRetriedOnce() async {
        let bridge = FakeBridge()
        bridge.list = [Self.upcoming("r1", "dentist", hours: 3)]
        var retries = 0
        let model = RemindersModel(client: { bridge },
                                   undelivered: .retryOnce(after: .seconds(5), sleep: { _ in
                                       await MainActor.run { retries += 1 }
                                       bridge.reachable = true
                                   }),
                                   now: { Self.now })
        await model.load()
        bridge.reachable = false
        await model.cancel(model.upcoming[0])
        XCTAssertEqual(retries, 1)
        XCTAssertEqual(bridge.cancelled, ["r1"], "the retry went through")
    }

    // MARK: - The words

    func testRowDetail() {
        XCTAssertEqual(ReminderRowText.detail(Self.fired("a", "x", minutesAgo: 180)), "Fired Tue 8 Dec 09:00")
        XCTAssertEqual(ReminderRowText.detail(Self.upcoming("b", "y", hours: 21, recurrence: .init(kind: "daily"))),
                       "Next Wed 9 Dec 09:00 · Every day")
        XCTAssertEqual(ReminderRowText.detail(Self.recent("c", "cancelled", daysAgo: 0)), "Cancelled · Tue 8 Dec 12:00")
    }

    // MARK: - Loads that overlap

    /// A load asked for while another is in flight is not dropped: it waits, then fetches
    /// again, so the list on screen is never the older response.
    func testALoadDuringAnotherInFlightEndsWithTheNewerList() async {
        let bridge = FakeBridge()
        bridge.list = [Self.fired("a", "call the plumber", minutesAgo: 5)]
        let gate = Gate()
        bridge.listGate = gate
        let model = iPhoneModel(bridge, FakeStore())
        let first = Task { await model.load() }
        while bridge.listCalls == 0 { await Task.yield() }
        // Answered from the Mac meanwhile: the bridge no longer lists it as waiting.
        bridge.list = [Self.recent("a", "done", daysAgo: 0)]
        bridge.listGate = nil
        let second = Task { await model.load() }
        await Task.yield()
        await gate.open()
        await first.value
        await second.value
        XCTAssertTrue(model.needsAttention.isEmpty, "the older response must not be the last word")
        XCTAssertEqual(model.recent.map(\.id), ["a"])
        XCTAssertEqual(bridge.listCalls, 2)
    }

    /// A notification tap opens the detail view only once a list fetched AFTER the tap is in.
    func testOpeningFromANotificationWaitsForAListThatHasTheReminder() async {
        let bridge = FakeBridge()
        let gate = Gate()
        bridge.listGate = gate
        let model = iPhoneModel(bridge, FakeStore())
        let stale = Task { await model.load() }
        while bridge.listCalls == 0 { await Task.yield() }
        bridge.list = [Self.fired("rnew", "start the pancakes", minutesAgo: 0)]
        bridge.listGate = nil
        model.openDetail("rnew")
        let fresh = Task { await model.load() }
        await gate.open()
        await stale.value
        await fresh.value
        XCTAssertEqual(model.detailPath, ["rnew"])
        XCTAssertEqual(model.item("rnew")?.text, "start the pancakes")
        XCTAssertTrue(model.presentsList)
    }

    // MARK: - One failed press does not undo another

    /// A press that fails restores ITS row only: a row another press closed meanwhile stays
    /// closed.
    func testAFailedPressRestoresOnlyItsOwnRow() async {
        let bridge = FakeBridge()
        bridge.list = [Self.fired("a", "water the plants", minutesAgo: 5),
                       Self.fired("b", "call the plumber", minutesAgo: 9)]
        bridge.failing = ["a"]
        bridge.onPress = { bridge, id in bridge.list.removeAll { $0.id == id } }
        let gate = Gate()
        let model = RemindersModel(client: { bridge },
                                   undelivered: .retryOnce(after: .seconds(5), sleep: { _ in await gate.wait() }),
                                   now: { Self.now })
        await model.load()
        let a = model.needsAttention.first { $0.id == "a" }!
        let b = model.needsAttention.first { $0.id == "b" }!
        let pressA = Task { await model.done(a) }
        await Task.yield()
        await model.done(b)
        XCTAssertEqual(bridge.done, ["b"])
        await gate.open()
        await pressA.value
        XCTAssertEqual(model.needsAttention.map(\.id), ["a"], "b was answered and must not come back")
        XCTAssertNotNil(model.notice)
    }

    // MARK: - A held press answers one fire

    /// A press held on the queue hides the fire it answered, not the reminder for good: once
    /// the replayed snooze has fired again, the new occurrence is shown.
    func testAHeldPressDoesNotHideTheNextFire() async {
        let bridge = FakeBridge()
        let first = Self.fired("r1", "start the pancakes", minutesAgo: 30)
        bridge.list = [first]
        let model = iPhoneModel(bridge, FakeStore())
        await model.load()
        bridge.reachable = false
        await model.snooze(model.needsAttention[0], .tenMinutes)
        XCTAssertTrue(model.needsAttention.isEmpty)

        // The replayer delivered the snooze, and it has fired again since.
        bridge.reachable = true
        bridge.list = [Self.fired("r1", "start the pancakes", minutesAgo: 2)]
        await model.load()
        XCTAssertEqual(model.needsAttention.map(\.id), ["r1"], "a new fire waits for a new answer")
    }

    // MARK: - A failed first load

    func testAFailedFirstLoadSaysSoRatherThanLoading() async {
        let bridge = FakeBridge()
        bridge.reachable = false
        let model = iPhoneModel(bridge, FakeStore())
        await model.load()
        XCTAssertFalse(model.hasLoaded)
        XCTAssertTrue(model.lastLoadFailed)
        XCTAssertEqual(RemindersListView.placeholder(hasLoaded: model.hasLoaded,
                                                     lastLoadFailed: model.lastLoadFailed,
                                                     empty: "Nothing."),
                       "Couldn't load reminders. Pull to try again.")
        bridge.reachable = true
        await model.load()
        XCTAssertFalse(model.lastLoadFailed)
        XCTAssertEqual(RemindersListView.placeholder(hasLoaded: true, lastLoadFailed: false, empty: "Nothing."),
                       "Nothing.")
        XCTAssertEqual(RemindersListView.placeholder(hasLoaded: false, lastLoadFailed: false, empty: "Nothing."),
                       "Loading…")
    }

    // MARK: - Needs attention on every state of the day

    /// The tab badge counts a waiting reminder in every state the day can be in, so every
    /// state draws Needs attention: the day as its first section, every other state above it.
    func testEveryDayStateDrawsNeedsAttention() {
        let states: [TodayDayBody] = [
            TodayDayBody(.loading, isBadgeFilterEmpty: false),
            TodayDayBody(.offline, isBadgeFilterEmpty: false),
            TodayDayBody(.noDayFile, isBadgeFilterEmpty: false),
            TodayDayBody(.unavailable("down"), isBadgeFilterEmpty: false),
        ]
        for state in states {
            XCTAssertTrue(state.drawsNeedsAttention && state.wrapsInNeedsAttention, "\(state)")
        }
    }

    // MARK: - Notes

    nonisolated static func withNotes(_ item: ReminderListItem, _ notes: [ReminderNote]) -> ReminderListItem {
        ReminderListItem(id: item.id, text: item.text, state: item.state, localTime: item.localTime,
                         zone: item.zone, recurrence: item.recurrence, nextFireUTC: item.nextFireUTC,
                         lastFiredAt: item.lastFiredAt, closedAt: item.closedAt,
                         firedCount: item.firedCount, needsAttention: item.needsAttention,
                         group: item.group, notes: notes)
    }

    nonisolated static func note(_ id: String, _ text: String, _ author: String = "user",
                                 minutesAgo: Double) -> ReminderNote {
        ReminderNote(id: id, text: text, author: author, at: now.addingTimeInterval(-minutesAgo * 60))
    }

    /// The detail view's notes are the bridge's, in order; adding and deleting go through the
    /// bridge client, and neither moves the reminder out of its group.
    func testNotesShowInOrderAndAreAddedAndDeletedThroughTheBridge() async throws {
        let bridge = FakeBridge()
        let notes = [Self.note("n1", "ask about the price", minutesAgo: 50),
                     Self.note("n2", "they open at 8", minutesAgo: 40),
                     Self.note("n3", "Decided: call Friday", "agent", minutesAgo: 30)]
        bridge.list = [Self.withNotes(Self.fired("r1", "call the plumber", minutesAgo: 60), notes)]
        bridge.onPress = { bridge, _ in
            var current = bridge.list[0].notes
            if let added = bridge.notesAdded.last, !current.contains(where: { $0.text == added.text }) {
                current.append(ReminderNote(id: "n4", text: added.text, author: "user", at: Self.now))
            }
            if let deleted = bridge.notesDeleted.last { current.removeAll { $0.id == deleted.noteId } }
            bridge.list = [Self.withNotes(bridge.list[0], current)]
        }
        let model = iPhoneModel(bridge, FakeStore())
        await model.load()
        let item = try XCTUnwrap(model.item("r1"))
        XCTAssertEqual(model.notes(for: item).map(\.text),
                       ["ask about the price", "they open at 8", "Decided: call Friday"])
        XCTAssertEqual(item.noteCount, 3)
        XCTAssertEqual(ReminderDetailText.byline(notes[2], zone: item.timeZone), "Jesse · Tue 8 Dec 11:30")

        let taken = await model.addNote("  bring the invoice ", to: item)
        XCTAssertTrue(taken)
        XCTAssertEqual(bridge.notesAdded.map(\.text), ["bring the invoice"])
        XCTAssertEqual(model.notes(for: try XCTUnwrap(model.item("r1"))).last?.text, "bring the invoice")
        XCTAssertNil(model.pendingNotes["r1"])
        XCTAssertEqual(model.needsAttention.map(\.id), ["r1"], "a note does not answer the reminder")

        await model.deleteNote(notes[0], from: try XCTUnwrap(model.item("r1")))
        XCTAssertEqual(bridge.notesDeleted.map(\.noteId), ["n1"])
        XCTAssertEqual(model.notes(for: try XCTUnwrap(model.item("r1"))).map(\.id), ["n2", "n3", "n4"])
        XCTAssertEqual(model.needsAttention.map(\.id), ["r1"])
    }

    /// Offline on the iPhone a note goes on the queue (shown as not sent), and a deletion is
    /// held off screen; the replayer sends both.
    func testOfflineNotesQueueAndReplay() async throws {
        let bridge = FakeBridge()
        bridge.list = [Self.withNotes(Self.upcoming("r1", "dentist", hours: 3),
                                      [Self.note("n1", "old thought", minutesAgo: 10)])]
        let store = FakeStore()
        let model = iPhoneModel(bridge, store)
        await model.load()
        let item = try XCTUnwrap(model.item("r1"))
        bridge.reachable = false
        let taken = await model.addNote("ask for the 9:30 slot", to: item)
        XCTAssertTrue(taken, "held on the queue counts as taken")
        XCTAssertEqual(model.pendingNotes["r1"]?.map(\.text), ["ask for the 9:30 slot"])
        XCTAssertEqual(model.pendingNotes["r1"]?.first?.isQueued, true)
        await model.deleteNote(item.notes[0], from: item)
        XCTAssertTrue(model.notes(for: item).isEmpty, "a held deletion is off screen")
        XCTAssertEqual(store.records.map(\.kind), [.reminderNoteAdd, .reminderNoteDelete])

        bridge.reachable = true
        let client = ReplayClient()
        let replayer = IntentReplayer(
            store: store,
            day: TodayDashboardModel(makeClient: { client }, now: { Self.now }),
            makeClient: { client },
            reminders: { bridge },
            now: { Self.now })
        _ = await replayer.replayAll()
        XCTAssertEqual(bridge.notesAdded.map(\.text), ["ask for the 9:30 slot"])
        XCTAssertEqual(bridge.notesDeleted.map(\.noteId), ["n1"])

        // The bridge now has it; the next list settles the pending note.
        bridge.list = [Self.withNotes(Self.upcoming("r1", "dentist", hours: 3),
                                      [ReminderNote(id: "n9", text: "ask for the 9:30 slot",
                                                    author: "user", at: Self.now)])]
        await model.load()
        XCTAssertNil(model.pendingNotes["r1"])
        XCTAssertEqual(model.notes(for: try XCTUnwrap(model.item("r1"))).map(\.id), ["n9"])
    }

    /// On the Mac a note the bridge cannot take is retried once and then handed back.
    func testAnOfflineNoteOnTheMacIsHandedBack() async throws {
        let bridge = FakeBridge()
        bridge.list = [Self.upcoming("r1", "dentist", hours: 3)]
        let model = macModel(bridge)
        await model.load()
        bridge.reachable = false
        let taken = await model.addNote("x", to: try XCTUnwrap(model.item("r1")))
        XCTAssertFalse(taken)
        XCTAssertNil(model.pendingNotes["r1"])
        XCTAssertNotNil(model.notice)
    }

    // MARK: - Discuss

    /// Discuss's context carries the reminder's id, its fields and its notes, in order, and
    /// its identity is the reminder's alone: the same on any day.
    func testDiscussBuildsAContextWithTheReminderAndItsNotes() async throws {
        let bridge = FakeBridge()
        bridge.list = [Self.withNotes(Self.fired("r7k2m9", "call the plumber", minutesAgo: 60),
                                      [Self.note("n1", "ask about the price", minutesAgo: 50),
                                       Self.note("n2", "Decided: call Friday", "agent", minutesAgo: 30)])]
        let model = iPhoneModel(bridge, FakeStore())
        await model.load()
        let context = model.discussContext(for: try XCTUnwrap(model.item("r7k2m9")))
        XCTAssertEqual(context.scopeKey, "reminder/reminder/item/standing/r7k2m9") // gitleaks:allow (an Ask scope key, not a credential)
        XCTAssertTrue(context.domain.resumesAcrossDays)
        let body = context.attachment.body
        XCTAssertTrue(body.contains("The reminder's id is r7k2m9."))
        XCTAssertTrue(body.contains("`add_reminder_note` (id r7k2m9)"))
        XCTAssertTrue(body.contains("Do not mark it done, do not snooze it, do not cancel it"))
        XCTAssertTrue(body.contains("Text: call the plumber"))
        XCTAssertTrue(body.contains("State: fired and waiting for an answer"))
        let first = try XCTUnwrap(body.range(of: "Owner: ask about the price"))
        let second = try XCTUnwrap(body.range(of: "Jesse: Decided: call Friday"))
        XCTAssertLessThan(first.lowerBound, second.lowerBound, "notes oldest first")
        // The same reminder a day later is the same conversation's key.
        let tomorrow = Calendar.current.date(byAdding: .day, value: 1, to: Self.now)!
        XCTAssertEqual(context.resumeWindowStart(now: tomorrow), .distantPast)
    }
}

/// A one-shot gate a test opens: everything waiting on it resumes together.
actor Gate {
    private var isOpen = false
    private var waiters: [CheckedContinuation<Void, Never>] = []

    func wait() async {
        if isOpen { return }
        await withCheckedContinuation { waiters.append($0) }
    }

    func open() {
        isOpen = true
        for w in waiters { w.resume() }
        waiters = []
    }
}
