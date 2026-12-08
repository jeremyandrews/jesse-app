import Foundation
import Observation
import JesseCore
import JesseNetworking

// THE REMINDERS LIST, shared by the iPhone and the Mac (RM4).
//
// A timed reminder reaches the owner as a push. Until this model, once the banner was gone
// nothing in either app showed it again, and a reminder that fired and was never answered
// stayed `fired` on the bridge for good. This is the one place both apps read the bridge's
// list from and answer a reminder: Done, Snooze, Cancel.
//
// The buttons go through the SAME `ReminderActionHandler` a notification's buttons do, with
// the same app's `ReminderUndeliveredPolicy`: on the iPhone a press the bridge cannot take
// waits on the existing offline capture queue for the existing replayer; on the Mac (which has
// no queue, RM2) it is retried once and then reported here. Cancel has no offline kind and
// is never queued: it says so, and puts the row back.
//
// NO POLLING. The shell refreshes on the triggers that can change the list: the app coming to
// the foreground, a pull, a reminder push arriving while the app is open, and every press.

/// A snooze the list offers.
public nonisolated enum ReminderSnoozeChoice: String, CaseIterable, Identifiable, Sendable {
    case tenMinutes
    case oneHour
    case tomorrowMorning

    public var id: String { rawValue }

    public var title: String {
        switch self {
        case .tenMinutes: return "10 minutes"
        case .oneHour: return "1 hour"
        case .tomorrowMorning: return "Tomorrow 09:00"
        }
    }

    /// The press this choice makes for `item` at `now`. "Tomorrow 09:00" is 09:00 on the
    /// day after `now`, on the reminder's own wall clock (its zone), not the device's.
    public func action(for item: ReminderListItem, now: Date) -> ReminderAction {
        switch self {
        case .tenMinutes: return .snooze(reminderId: item.id, minutes: 10)
        case .oneHour: return .snooze(reminderId: item.id, minutes: 60)
        case .tomorrowMorning:
            return .snoozeUntil(reminderId: item.id,
                                until: Self.tomorrowMorning(after: now, in: item.timeZone))
        }
    }

    /// 09:00 tomorrow in `zone`.
    public static func tomorrowMorning(after now: Date, in zone: TimeZone) -> Date {
        var calendar = Calendar(identifier: .gregorian)
        calendar.timeZone = zone
        let today = calendar.startOfDay(for: now)
        let tomorrow = calendar.date(byAdding: .day, value: 1, to: today) ?? now
        return calendar.date(bySettingHour: 9, minute: 0, second: 0, of: tomorrow) ?? tomorrow
    }
}

@MainActor
@Observable
public final class RemindersModel {
    nonisolated deinit {}

    /// Every reminder the bridge last listed.
    public private(set) var items: [ReminderListItem] = []
    /// Whether a list has ever arrived. Until then the attention section draws nothing.
    public private(set) var hasLoaded = false
    public private(set) var isLoading = false
    /// One line about the last press that did not simply land.
    public var notice: String?
    /// Whether the All reminders list is up. Shell-owned presentation, model-held so a
    /// notification tap can raise it from anywhere.
    public var presentsList = false
    /// The reminder a tapped notification asked to see; the list scrolls to it and marks it.
    public var focusedReminderId: String?

    /// Reminders with a press held on the offline queue (iPhone): kept off Needs attention
    /// until the bridge has the press, so the row a person just answered does not come back
    /// on the next refresh while it waits.
    private var held: Set<String> = []

    private let client: @MainActor () -> any ReminderManaging
    private let handler: ReminderActionHandler
    private let now: @MainActor () -> Date

    public init(client: @escaping @MainActor () -> any ReminderManaging,
                undelivered: ReminderUndeliveredPolicy,
                now: @escaping @MainActor () -> Date = { Date() }) {
        self.client = client
        self.now = now
        self.handler = ReminderActionHandler(client: { client() }, undelivered: undelivered, now: now)
    }

    // MARK: - The groups

    /// Fired and not done, newest fire first. The Today tab's section and its badge.
    public var needsAttention: [ReminderListItem] {
        items.filter { $0.group == .attention && !held.contains($0.id) }
            .sorted { ($0.lastFiredAt ?? .distantPast) > ($1.lastFiredAt ?? .distantPast) }
    }

    /// Still to fire, soonest first.
    public var upcoming: [ReminderListItem] {
        items.filter { $0.group == .upcoming }
            .sorted { ($0.nextFireUTC ?? .distantFuture) < ($1.nextFireUTC ?? .distantFuture) }
    }

    /// Done, cancelled or missed in the last 30 days, most recent first.
    public var recent: [ReminderListItem] {
        let cutoff = now().addingTimeInterval(-Self.recentDays * 86_400)
        return items.filter { $0.group == .recent && Self.closedOrFired($0) >= cutoff }
            .sorted { Self.closedOrFired($0) > Self.closedOrFired($1) }
    }

    public var attentionCount: Int { needsAttention.count }

    /// How far back Recent reaches; the bridge keeps a closed reminder as long.
    public nonisolated static let recentDays: Double = 30

    private static func closedOrFired(_ r: ReminderListItem) -> Date {
        r.closedAt ?? r.lastFiredAt ?? .distantPast
    }

    // MARK: - Loading

    /// Fetch the list. A failure keeps the last list on screen: an unreachable bridge is not
    /// evidence that a reminder went away.
    public func load() async {
        guard !isLoading else { return }
        isLoading = true
        defer { isLoading = false }
        do {
            let list = try await client().listReminders()
            items = list
            hasLoaded = true
            // A held press the bridge has now applied shows as a changed row; one whose row is
            // still waiting stays held.
            held = held.filter { id in list.contains { $0.id == id && $0.group == .attention } }
        } catch {
            // Silent: the Today screen already says when the bridge cannot be reached.
        }
    }

    // MARK: - The buttons

    /// Done: acknowledge the latest fire (a one-off finishes; a series keeps running).
    public func done(_ item: ReminderListItem) async {
        await press(.done(reminderId: item.id), on: item)
    }

    public func snooze(_ item: ReminderListItem, _ choice: ReminderSnoozeChoice) async {
        await press(choice.action(for: item, now: now()), on: item)
    }

    /// Cancel: it will not fire again. Never queued.
    public func cancel(_ item: ReminderListItem) async {
        let before = items
        items.removeAll { $0.id == item.id }
        do {
            switch try await client().reminderCancel(id: item.id) {
            case .applied, .unknownReminder:
                notice = nil
                await load()
            case .refused(_, let message):
                items = before
                notice = message.isEmpty ? "The bridge refused to cancel that reminder." : message
            }
        } catch {
            items = before
            notice = "Couldn't reach Jesse, so the reminder was not cancelled. Try again when you're back online."
        }
    }

    private func press(_ action: ReminderAction, on item: ReminderListItem) async {
        let before = items
        // Off Needs attention at once: the row answers the tap before the network does.
        items.removeAll { $0.id == item.id }
        switch await handler.handle(action) {
        case .applied:
            notice = nil
            await load()
        case .dropped:
            // A reminder the bridge no longer has, or a refusal: the list is what is true.
            notice = nil
            await load()
        case .queued:
            held.insert(item.id)
            items = before
            notice = "Saved. It will reach Jesse when the bridge is back."
        case .lost:
            items = before
            notice = "Couldn't reach Jesse, so that did not go through. Try again when you're back online."
        }
    }
}

/// What the two apps' notification delegates do with a reminder push for the list (RM4).
public nonisolated enum ReminderNotificationRefresh {
    /// Whether a delivered notification is a timed reminder: its category, or its id.
    public static func isReminder(categoryIdentifier: String, userInfo: [AnyHashable: Any]) -> Bool {
        categoryIdentifier == ReminderNotification.categoryIdentifier
            || ReminderNotification.reminderId(in: userInfo) != nil
    }

    /// A reminder's body was tapped: raise All reminders on that reminder, and refresh it.
    @MainActor
    public static func open(_ id: String, in model: RemindersModel) {
        model.focusedReminderId = id
        model.presentsList = true
        Task { await model.load() }
    }
}
