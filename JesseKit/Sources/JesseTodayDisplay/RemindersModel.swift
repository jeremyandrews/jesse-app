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
// no queue, RM2) it is retried once and then reported here. Cancel and the notes on a
// reminder (RM5) follow the same rule.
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

/// A note the owner wrote that the bridge does not have yet: in flight, or (iPhone) waiting
/// on the offline queue. Drawn under the reminder's notes, marked as not sent.
public nonisolated struct PendingReminderNote: Equatable, Sendable, Identifiable {
    public let id: UUID
    public let text: String
    public let at: Date
    /// On the offline queue, waiting for the bridge (rather than in flight).
    public var isQueued: Bool

    /// The key the note is sent with, on every attempt: how the bridge keeps it once, and
    /// how this app recognises it in the next list.
    public var key: String { id.uuidString }
}

/// What a reminder's own screen shows (`RemindersModel.detailState`).
public nonisolated enum ReminderDetailState: Equatable, Sendable {
    case shown(ReminderListItem)
    /// Not in the list yet, and a list is on its way.
    case loading
    /// Not in the list, and the last request for one failed: say so, and offer to try again.
    case failed
    /// A list arrived without it: the bridge no longer keeps it.
    case gone
}

@MainActor
@Observable
public final class RemindersModel {
    nonisolated deinit {}

    /// Every reminder the bridge last listed.
    public private(set) var items: [ReminderListItem] = [] {
        didSet { if !batching { regroup() } }
    }
    /// Whether a list has ever arrived. Until then the attention section draws nothing.
    public private(set) var hasLoaded = false
    /// Whether the last list request failed. With `hasLoaded` false, All reminders says the
    /// list could not be loaded rather than "Loading…" for ever.
    public private(set) var lastLoadFailed = false
    /// Whether a list request is in flight.
    public var isLoading: Bool { loadTask != nil }
    /// One line about the last press that did not simply land.
    public var notice: String?
    /// Whether the All reminders list is up. Shell-owned presentation, model-held so a
    /// notification tap can raise it from anywhere.
    public var presentsList = false
    /// The reminder a tapped notification asked to see; the list scrolls to it and marks it.
    public var focusedReminderId: String?
    /// The All reminders stack: empty for the list, one reminder id for its detail view.
    public var detailPath: [String] = []

    // The groups, kept rather than computed on every read: the toolbar, the badge and both
    // lists read them several times a render. Rebuilt whenever the list or a held press
    // changes.
    public private(set) var needsAttention: [ReminderListItem] = []
    public private(set) var upcoming: [ReminderListItem] = []
    public private(set) var recent: [ReminderListItem] = []

    /// Notes written here that the bridge does not have yet, by reminder id.
    public private(set) var pendingNotes: [String: [PendingReminderNote]] = [:]
    /// Notes deleted here that the bridge still has (in flight, or queued on the iPhone), by
    /// reminder id. A note's id is unique only within its reminder, so a deletion hides that
    /// note on that reminder and nowhere else.
    public private(set) var deletedNotes: [String: Set<String>] = [:]

    /// Presses held on the offline queue (iPhone), by reminder id, each with the fire it
    /// answered (`lastFiredAt` when it was pressed). The row stays off Needs attention until
    /// the bridge has the press, so the row a person just answered does not come back on the
    /// next refresh while it waits — but only for THAT fire: once the reminder fires again it
    /// is a new occurrence, waiting for a new answer, and it shows.
    private var held: [String: Date?] = [:] {
        didSet { if !batching { regroup() } }
    }
    /// Set while a refresh changes the list and the held presses together, so the groups are
    /// rebuilt once for both rather than once for each.
    private var batching = false

    private let client: @MainActor () -> any ReminderManaging
    private let handler: ReminderActionHandler
    private let now: @MainActor () -> Date

    /// The list request in flight, and whether another was asked for while it ran.
    private var loadTask: Task<Void, Never>?
    private var reloadWanted = false

    public init(client: @escaping @MainActor () -> any ReminderManaging,
                undelivered: ReminderUndeliveredPolicy,
                now: @escaping @MainActor () -> Date = { Date() }) {
        self.client = client
        self.now = now
        self.handler = ReminderActionHandler(client: { client() }, undelivered: undelivered, now: now)
    }

    // MARK: - The groups

    public var attentionCount: Int { needsAttention.count }

    /// How far back Recent reaches; the bridge keeps a closed reminder as long.
    public nonisolated static let recentDays: Double = 30

    private static func closedOrFired(_ r: ReminderListItem) -> Date {
        r.closedAt ?? r.lastFiredAt ?? .distantPast
    }

    /// The reminder with this id, as last listed.
    public func item(_ id: String) -> ReminderListItem? {
        items.first { $0.id == id }
    }

    /// What one reminder's own screen shows: the reminder; or, while it is not in the list,
    /// whether a list is on its way, could not be fetched, or came back without it.
    public func detailState(_ id: String) -> ReminderDetailState {
        if let item = item(id) { return .shown(item) }
        if isLoading || (!hasLoaded && !lastLoadFailed) { return .loading }
        if lastLoadFailed { return .failed }
        return .gone
    }

    private func regroup() {
        let cutoff = now().addingTimeInterval(-Self.recentDays * 86_400)
        var attention: [ReminderListItem] = []
        var next: [ReminderListItem] = []
        var closed: [ReminderListItem] = []
        for item in items {
            switch item.group {
            case .attention:
                if !isHeld(item) { attention.append(item) }
            case .upcoming:
                next.append(item)
            case .recent:
                if Self.closedOrFired(item) >= cutoff { closed.append(item) }
            }
        }
        needsAttention = attention.sorted {
            ($0.lastFiredAt ?? .distantPast) > ($1.lastFiredAt ?? .distantPast)
        }
        upcoming = next.sorted {
            ($0.nextFireUTC ?? .distantFuture) < ($1.nextFireUTC ?? .distantFuture)
        }
        recent = closed.sorted { Self.closedOrFired($0) > Self.closedOrFired($1) }
    }

    /// Whether a press held on the queue answered this row's CURRENT fire.
    private func isHeld(_ item: ReminderListItem) -> Bool {
        guard let answered = held[item.id] else { return false }
        return answered == item.lastFiredAt
    }

    // MARK: - Loading

    /// Fetch the list. A failure keeps the last list on screen: an unreachable bridge is not
    /// evidence that a reminder went away.
    ///
    /// One request at a time, and never a stale one: a load asked for while another is in
    /// flight waits for it and then fetches again, so a press's refresh, a push's or a
    /// notification tap's always ends with a list fetched after it was asked for. Every
    /// caller returns only once that list (or its failure) is in.
    public func load() async {
        requestLoad()
        await loadTask?.value
    }

    /// Ask for a list without waiting for it: starts a request, or (one already running)
    /// marks that another is wanted once it lands. `isLoading` is true from this call on, so a
    /// view drawn right after it says "Loading…" rather than reading the previous list as
    /// the answer.
    public func requestLoad() {
        if loadTask == nil {
            startLoad()
        } else {
            reloadWanted = true
        }
    }

    private func startLoad() {
        loadTask = Task { @MainActor in
            repeat {
                self.reloadWanted = false
                await self.fetchOnce()
            } while self.reloadWanted
            self.loadTask = nil
        }
    }

    private func fetchOnce() async {
        do {
            let list = try await client().listReminders()
            batching = true
            items = list
            reconcile(list)
            batching = false
            regroup()
            hasLoaded = true
            lastLoadFailed = false
        } catch {
            // Silent: the Today screen already says when the bridge cannot be reached.
            lastLoadFailed = true
        }
    }

    /// Bring the held presses and the unsent notes in line with what the bridge now says.
    /// With nothing held here, there is nothing to look up.
    private func reconcile(_ list: [ReminderListItem]) {
        guard !held.isEmpty || !pendingNotes.isEmpty || !deletedNotes.isEmpty else { return }
        let byId = Dictionary(list.map { ($0.id, $0) }, uniquingKeysWith: { a, _ in a })
        // A held press the bridge has now applied shows as a changed row (no longer waiting,
        // or waiting on a later fire); one whose row is still waiting on the same fire stays.
        if !held.isEmpty {
            let still = held.filter { id, answered in
                guard let row = byId[id] else { return false }
                return row.group == .attention && row.lastFiredAt == answered
            }
            if still.count != held.count { held = still }
        }
        // A note written here is settled once the bridge has a note with its key; a note on a
        // reminder the bridge no longer has is gone with it. Never by its words: the same
        // words written twice are two notes.
        if !pendingNotes.isEmpty {
            var still: [String: [PendingReminderNote]] = [:]
            for (id, notes) in pendingNotes {
                guard let row = byId[id] else { continue }
                let keys = Set(row.notes.compactMap(\.clientKey))
                let left = notes.filter { !keys.contains($0.key) }
                if !left.isEmpty { still[id] = left }
            }
            pendingNotes = still
        }
        // A deletion is settled once that reminder no longer has the note.
        if !deletedNotes.isEmpty {
            var still: [String: Set<String>] = [:]
            for (id, gone) in deletedNotes {
                guard let row = byId[id] else { continue }
                let left = gone.intersection(row.notes.map(\.id))
                if !left.isEmpty { still[id] = left }
            }
            deletedNotes = still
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

    /// Cancel: it will not fire again. Through the same offline rule as Done and Snooze: held
    /// on the iPhone's queue, retried once on the Mac.
    public func cancel(_ item: ReminderListItem) async {
        await press(.cancel(reminderId: item.id), on: item)
    }

    private func press(_ action: ReminderAction, on item: ReminderListItem) async {
        // Off the list at once: the row answers the tap before the network does.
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
            held.updateValue(item.lastFiredAt, forKey: item.id)
            restore(item)
            notice = "Saved. It will reach Jesse when the bridge is back."
        case .lost:
            restore(item)
            notice = "Couldn't reach Jesse, so that did not go through. Try again when you're back online."
        }
    }

    /// Put back ONE row a press took off, unless a load has brought it back already. Never
    /// the whole list as it was before the press: another press may have changed other
    /// rows since, and those must stay as they are.
    private func restore(_ item: ReminderListItem) {
        guard !items.contains(where: { $0.id == item.id }) else { return }
        items.append(item)
    }

    // MARK: - Notes

    /// The notes to draw for `item`: the bridge's, minus any deleted here and not yet gone
    /// there, oldest first.
    public func notes(for item: ReminderListItem) -> [ReminderNote] {
        let gone = deletedNotes[item.id] ?? []
        return gone.isEmpty ? item.notes : item.notes.filter { !gone.contains($0.id) }
    }

    /// Add a note. Returns whether it was taken (sent, or held on the iPhone's queue); `false`
    /// means it did not go through and the words are still the caller's.
    @discardableResult
    public func addNote(_ text: String, to item: ReminderListItem) async -> Bool {
        let words = text.trimmingCharacters(in: .whitespacesAndNewlines)
        guard !words.isEmpty else { return false }
        let pending = PendingReminderNote(id: UUID(), text: words, at: now(), isQueued: false)
        pendingNotes[item.id, default: []].append(pending)
        switch await handler.handle(.addNote(reminderId: item.id, text: words, key: pending.key)) {
        case .applied:
            notice = nil
            await load()
            dropPending(pending.id, from: item.id)
            return true
        case .dropped:
            dropPending(pending.id, from: item.id)
            notice = "Jesse didn't keep that note."
            await load()
            return false
        case .queued:
            markQueued(pending.id, on: item.id)
            notice = "Saved offline. The note sends when Jesse is back."
            return true
        case .lost:
            dropPending(pending.id, from: item.id)
            notice = "Couldn't reach Jesse, so the note was not saved. Try again when you're back online."
            return false
        }
    }

    /// Delete one of the owner's own notes.
    public func deleteNote(_ note: ReminderNote, from item: ReminderListItem) async {
        deletedNotes[item.id, default: []].insert(note.id)
        switch await handler.handle(.deleteNote(reminderId: item.id, noteId: note.id)) {
        case .applied, .dropped:
            notice = nil
            await load()
        case .queued:
            notice = "Saved. It will reach Jesse when the bridge is back."
        case .lost:
            deletedNotes[item.id]?.remove(note.id)
            if deletedNotes[item.id]?.isEmpty == true { deletedNotes[item.id] = nil }
            notice = "Couldn't reach Jesse, so the note was not deleted. Try again when you're back online."
        }
    }

    private func dropPending(_ id: UUID, from reminderId: String) {
        pendingNotes[reminderId]?.removeAll { $0.id == id }
        if pendingNotes[reminderId]?.isEmpty == true { pendingNotes[reminderId] = nil }
    }

    private func markQueued(_ id: UUID, on reminderId: String) {
        guard let i = pendingNotes[reminderId]?.firstIndex(where: { $0.id == id }) else { return }
        pendingNotes[reminderId]?[i].isQueued = true
    }

    // MARK: - Navigation

    /// Raise All reminders on one reminder's detail view: a tapped row on the Today tab, a
    /// tapped notification.
    public func openDetail(_ id: String) {
        focusedReminderId = id
        detailPath = [id]
        presentsList = true
    }
}

/// What the two apps' notification delegates do with a reminder push for the list (RM4).
public nonisolated enum ReminderNotificationRefresh {
    /// Whether a delivered notification is a timed reminder: its category, or its id.
    public static func isReminder(categoryIdentifier: String, userInfo: [AnyHashable: Any]) -> Bool {
        categoryIdentifier == ReminderNotification.categoryIdentifier
            || ReminderNotification.reminderId(in: userInfo) != nil
    }

    /// A reminder's body was tapped: open that reminder's detail view, and refresh it.
    @MainActor
    public static func open(_ id: String, in model: RemindersModel) {
        model.openDetail(id)
        model.requestLoad()
    }
}
