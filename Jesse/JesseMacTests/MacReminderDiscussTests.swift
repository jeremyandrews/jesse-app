import XCTest
import SwiftData
@testable import Jesse_Mac
import JesseCore
import JesseNetworking
import JesseAsk
import JesseTodayDisplay

/// RM5: Discuss on a reminder through the Mac's own Ask opener. Resume is keyed on the
/// reminder's id with no same-day limit, so a second Discuss on another day reopens the same
/// conversation; a Health or Ops reading keeps today's rule.
@MainActor
final class MacReminderDiscussTests: XCTestCase {

    private func coordinator() -> MacCoordinator {
        MacCoordinator(configStore: MacConfigStore(config: JesseConfig(host: "studio", port: 8765, token: "tok")))
    }

    private let reminder = ReminderListItem(
        id: "r7k2m9", text: "call the plumber", state: "fired", zone: "Europe/Rome",
        lastFiredAt: Date(), firedCount: 1, needsAttention: true, group: .attention,
        notes: [ReminderNote(id: "n1", text: "ask about the price", author: "user", at: Date())])

    /// A conversation that was had (in the store) about the reminder, started `daysAgo`.
    private func had(_ context: AskContext, daysAgo: Int, in store: ModelContext) -> JesseThread {
        let created = Calendar.current.date(byAdding: .day, value: -daysAgo, to: Date())!
        let thread = JesseThread(title: context.title, mode: .ask, createdAt: created)
        thread.askScopeKey = context.scopeKey
        thread.askScopeTitle = context.title
        store.insert(thread)
        return thread
    }

    func testDiscussResumesTheSameConversationOnALaterDay() throws {
        let store = try MacTestFixtures.context()
        let coordinator = coordinator()
        let discuss = ReminderAsk.context(for: reminder)
        let earlier = had(discuss, daysAgo: 3, in: store)
        let opened = MacAskOpener.open(discuss, coordinator: coordinator, modelContext: store)
        XCTAssertEqual(opened.id, earlier.id)
        XCTAssertEqual(coordinator.attachedContext(for: earlier.id), discuss.promptText)
    }

    func testAnOpsOrHealthReadingFromYesterdayStillStartsFresh() throws {
        let store = try MacTestFixtures.context()
        let reading = AskContext(
            domain: AskDomain(key: "health", label: "Health") { _, _, _, s in s },
            scope: .page, area: "macros",
            timeRange: AskTimeRange(label: "today", key: "day-2026-12-08"),
            title: "Macros · Today", subject: "today's macros", facts: AskFacts(lines: ["1"]))
        _ = had(reading, daysAgo: 1, in: store)
        XCTAssertNil(MacAskOpener.resumable(reading, modelContext: store))
        let discuss = ReminderAsk.context(for: reminder)
        _ = had(discuss, daysAgo: 1, in: store)
        XCTAssertNotNil(MacAskOpener.resumable(discuss, modelContext: store))
    }

    func testAnArchivedDiscussionIsNotResumed() throws {
        let store = try MacTestFixtures.context()
        let discuss = ReminderAsk.context(for: reminder)
        had(discuss, daysAgo: 2, in: store).isArchived = true
        XCTAssertNil(MacAskOpener.resumable(discuss, modelContext: store))
    }
}
