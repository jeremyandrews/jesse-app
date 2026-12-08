import SwiftUI
import JesseNetworking

// The Reminders surface's views, shared by the iPhone and the Mac (RM4): the Needs attention
// section at the top of the Today tab, and the All reminders list. See `RemindersModel`.

/// **Needs attention**: every reminder that fired and nobody has answered, newest first, as a
/// `List` section. Draws nothing at all when there is none, so a day with no unanswered
/// reminder looks exactly as it did.
public struct RemindersAttentionSection: View {
    @Bindable var model: RemindersModel

    public init(model: RemindersModel) {
        self.model = model
    }

    public var body: some View {
        let rows = model.needsAttention
        if !rows.isEmpty {
            Section {
                ForEach(rows) { item in
                    ReminderRow(item: item, model: model)
                }
                if let notice = model.notice {
                    ReminderNoticeRow(message: notice) { model.notice = nil }
                }
            } header: {
                HStack {
                    Label(rows.count == 1 ? "1 reminder needs you" : "\(rows.count) reminders need you",
                          systemImage: "bell.badge")
                    Spacer()
                    Button("All reminders") { model.presentsList = true }
                        .font(.caption)
                        .buttonStyle(.borderless)
                        .accessibilityHint("Upcoming and recent reminders as well")
                }
            }
            .accessibilityIdentifier("reminders.attention")
        }
    }
}

/// The toolbar button that opens All reminders, there even when nothing needs attention.
public struct RemindersToolbarButton: View {
    @Bindable var model: RemindersModel

    public init(model: RemindersModel) {
        self.model = model
    }

    public var body: some View {
        Button {
            model.presentsList = true
        } label: {
            Label("Reminders", systemImage: model.attentionCount > 0 ? "bell.badge" : "bell")
        }
        .accessibilityLabel(model.attentionCount > 0
                            ? "Reminders, \(model.attentionCount) need you" : "Reminders")
        .accessibilityIdentifier("reminders.open")
    }
}

/// One reminder: its text, when it fired or fires next, how many notes it has, and the
/// buttons that apply. Tapping the text opens the reminder's detail view; its context menu
/// offers Open and Discuss.
struct ReminderRow: View {
    let item: ReminderListItem
    @Bindable var model: RemindersModel
    var isFocused = false
    @Environment(\.reminderDiscussRequest) private var discuss

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Button {
                model.openDetail(item.id)
            } label: {
                VStack(alignment: .leading, spacing: 4) {
                    HStack(alignment: .firstTextBaseline) {
                        Text(item.text)
                            .font(.body.weight(item.group == .attention ? .semibold : .regular))
                            .fixedSize(horizontal: false, vertical: true)
                            .frame(maxWidth: .infinity, alignment: .leading)
                        if item.noteCount > 0 {
                            ReminderNoteCountBadge(count: item.noteCount)
                        }
                    }
                    Text(ReminderRowText.detail(item))
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
                .contentShape(Rectangle())
            }
            .buttonStyle(.plain)
            .accessibilityHint("Opens the reminder, its notes and Discuss")
            .accessibilityIdentifier("reminder.open.\(item.id)")
            ReminderActionButtons(item: item, model: model, compact: true)
        }
        .padding(.vertical, 2)
        .listRowBackground(isFocused ? Color.accentColor.opacity(0.12) : nil)
        .accessibilityElement(children: .contain)
        .contextMenu {
            Button {
                model.openDetail(item.id)
            } label: {
                Label("Open", systemImage: "doc.text")
            }
            if let discuss {
                Button {
                    discuss(item)
                } label: {
                    Label("Discuss", systemImage: "bubble.left.and.bubble.right")
                }
            }
        }
        .id(item.id)
    }
}

/// The small count of notes beside a row's text.
struct ReminderNoteCountBadge: View {
    let count: Int

    var body: some View {
        Label("\(count)", systemImage: "note.text")
            .labelStyle(.titleAndIcon)
            .font(.caption2.weight(.medium))
            .foregroundStyle(.secondary)
            .padding(.horizontal, 6)
            .padding(.vertical, 2)
            .background(Capsule().fill(Color.secondary.opacity(0.15)))
            .accessibilityLabel(count == 1 ? "1 note" : "\(count) notes")
    }
}

/// Done, Snooze and Cancel, where they apply. In a row Snooze is a menu; in the detail view
/// (`compact: false`) its three choices are buttons of their own, all in view.
struct ReminderActionButtons: View {
    let item: ReminderListItem
    @Bindable var model: RemindersModel
    var compact: Bool

    var body: some View {
        if item.canMarkDone || item.canSnooze || item.canCancel {
            VStack(alignment: .leading, spacing: 8) {
                HStack(spacing: 10) {
                    if item.canMarkDone {
                        Button {
                            Task { await model.done(item) }
                        } label: {
                            Label("Done", systemImage: "checkmark")
                        }
                        .accessibilityIdentifier("reminder.done.\(item.id)")
                    }
                    if item.canSnooze && compact {
                        Menu {
                            ForEach(ReminderSnoozeChoice.allCases) { choice in
                                Button(choice.title) {
                                    Task { await model.snooze(item, choice) }
                                }
                            }
                        } label: {
                            Label("Snooze", systemImage: "zzz")
                        }
                        .accessibilityIdentifier("reminder.snooze.\(item.id)")
                    }
                    if item.canCancel {
                        Button(role: .destructive) {
                            Task { await model.cancel(item) }
                        } label: {
                            Label("Cancel", systemImage: "xmark")
                        }
                        .accessibilityIdentifier("reminder.cancel.\(item.id)")
                    }
                }
                if item.canSnooze && !compact {
                    // One line where it fits (the Mac); on a phone the label goes above its
                    // choices, and only a very narrow width stacks them. Never a word broken
                    // across lines: every piece keeps its natural width.
                    ViewThatFits(in: .horizontal) {
                        HStack(spacing: 10) {
                            snoozeLabel
                            snoozeChoices
                        }
                        VStack(alignment: .leading, spacing: 6) {
                            snoozeLabel
                            HStack(spacing: 10) { snoozeChoices }
                        }
                        VStack(alignment: .leading, spacing: 6) {
                            snoozeLabel
                            snoozeChoices
                        }
                    }
                }
            }
            // Words as well as symbols, and each button its own natural size: a List row
            // otherwise draws a bordered Label as a bare, stretched symbol.
            .labelStyle(.titleAndIcon)
            .buttonStyle(.bordered)
            .controlSize(.small)
            .fixedSize(horizontal: false, vertical: true)
        }
    }

    private var snoozeLabel: some View {
        Label("Snooze", systemImage: "zzz")
            .font(.callout)
            .foregroundStyle(.secondary)
            .fixedSize()
    }

    @ViewBuilder
    private var snoozeChoices: some View {
        ForEach(ReminderSnoozeChoice.allCases) { choice in
            Button {
                Task { await model.snooze(item, choice) }
            } label: {
                Text(choice.title).fixedSize()
            }
            .accessibilityIdentifier("reminder.snooze.\(choice.rawValue).\(item.id)")
        }
    }
}

/// The words under a reminder's text. Pure, so the phrasing is testable.
public nonisolated enum ReminderRowText {
    /// "Fired 09:00, Tue 8 Dec" / "Next Wed 9 Dec 07:30 · Every day" / "Done · fired Tue 8 Dec 09:00".
    public static func detail(_ item: ReminderListItem) -> String {
        let zone = item.timeZone
        switch item.group {
        case .attention:
            let fired = item.lastFiredAt.map { "Fired " + stamp($0, zone) } ?? "Fired"
            return [fired, item.recurrence?.summary].compactMap { $0 }.joined(separator: " · ")
        case .upcoming:
            var parts: [String] = []
            if let next = item.nextFireUTC {
                parts.append((item.snoozedUntilUTC == next ? "Snoozed until " : "Next ") + stamp(next, zone))
            }
            if let rule = item.recurrence?.summary { parts.append(rule) }
            return parts.isEmpty ? "Upcoming" : parts.joined(separator: " · ")
        case .recent:
            let what: String
            switch item.state {
            case "cancelled": what = "Cancelled"
            case "missed": what = "Missed"
            default: what = "Done"
            }
            let when = (item.closedAt ?? item.lastFiredAt).map { " · " + stamp($0, zone) } ?? ""
            return what + when
        }
    }

    /// "Tue 8 Dec 09:00", on the reminder's own wall clock.
    public static func stamp(_ date: Date, _ zone: TimeZone) -> String {
        StampFormatters.shared.string(from: date, in: zone)
    }
}

/// One `DateFormatter` per zone, built once: a row's stamp is drawn on every render.
nonisolated final class StampFormatters: @unchecked Sendable {
    static let shared = StampFormatters()
    private let lock = NSLock()
    private var byZone: [String: DateFormatter] = [:]

    func string(from date: Date, in zone: TimeZone) -> String {
        lock.lock()
        defer { lock.unlock() }
        let f: DateFormatter
        if let cached = byZone[zone.identifier] {
            f = cached
        } else {
            f = DateFormatter()
            f.locale = Locale(identifier: "en_GB")
            f.timeZone = zone
            f.dateFormat = "EEE d MMM HH:mm"
            byZone[zone.identifier] = f
        }
        return f.string(from: date)
    }
}

struct ReminderNoticeRow: View {
    let message: String
    let dismiss: () -> Void

    var body: some View {
        HStack(alignment: .top) {
            Image(systemName: "exclamationmark.circle")
            Text(message).font(.callout).fixedSize(horizontal: false, vertical: true)
            Spacer()
            Button("Dismiss", action: dismiss).buttonStyle(.borderless).font(.caption)
        }
        .foregroundStyle(.secondary)
    }
}

/// **All reminders**: Needs attention, Upcoming and Recent, with Done, Snooze and Cancel on
/// the rows they apply to. Pulled to refresh; refreshed on appearing.
public struct RemindersListView: View {
    @Bindable var model: RemindersModel

    public init(model: RemindersModel) {
        self.model = model
    }

    public var body: some View {
        ScrollViewReader { proxy in
            List {
                if let notice = model.notice {
                    ReminderNoticeRow(message: notice) { model.notice = nil }
                }
                section("Needs attention", model.needsAttention,
                        empty: "Nothing waiting for you.")
                section("Upcoming", model.upcoming, empty: "No reminder is set.")
                section("Recent", model.recent, empty: "Nothing in the last 30 days.")
            }
            .refreshable { await model.load() }
            .task {
                await model.load()
                if let id = model.focusedReminderId {
                    withAnimation { proxy.scrollTo(id, anchor: .center) }
                }
            }
            .onChange(of: model.focusedReminderId) { _, id in
                guard let id else { return }
                withAnimation { proxy.scrollTo(id, anchor: .center) }
            }
        }
        .navigationTitle("Reminders")
        .accessibilityIdentifier("reminders.list")
    }

    /// What an empty section says: its own empty line once a list has arrived; until then
    /// "Loading…", or, when the request failed, that it could not be loaded.
    public nonisolated static func placeholder(hasLoaded: Bool, lastLoadFailed: Bool,
                                               empty: String) -> String {
        if hasLoaded { return empty }
        return lastLoadFailed ? "Couldn't load reminders. Pull to try again." : "Loading…"
    }

    @ViewBuilder
    private func section(_ title: String, _ rows: [ReminderListItem], empty: String) -> some View {
        Section(title) {
            if rows.isEmpty {
                Text(Self.placeholder(hasLoaded: model.hasLoaded,
                                      lastLoadFailed: model.lastLoadFailed, empty: empty))
                    .font(.callout)
                    .foregroundStyle(.secondary)
            } else {
                ForEach(rows) { item in
                    ReminderRow(item: item, model: model,
                                isFocused: item.id == model.focusedReminderId)
                }
            }
        }
    }
}

/// All reminders in its own stack with a Done button, for a sheet.
public struct RemindersScreen: View {
    @Bindable var model: RemindersModel

    public init(model: RemindersModel) {
        self.model = model
    }

    public var body: some View {
        NavigationStack(path: $model.detailPath) {
            RemindersListView(model: model)
                .toolbar {
                    ToolbarItem(placement: .confirmationAction) {
                        Button("Done") {
                            model.presentsList = false
                            model.focusedReminderId = nil
                            model.detailPath = []
                        }
                    }
                }
                .navigationDestination(for: String.self) { id in
                    ReminderDetailView(model: model, reminderId: id)
                }
        }
        // Discuss from a row or the detail view opens its conversation over this sheet.
        .reminderDiscussPresenter(model: model)
        #if os(macOS)
        .frame(minWidth: 480, minHeight: 520)
        #endif
    }
}
