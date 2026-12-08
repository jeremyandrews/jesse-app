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

/// One reminder: its text, when it fired or fires next, and the buttons that apply.
struct ReminderRow: View {
    let item: ReminderListItem
    @Bindable var model: RemindersModel
    var isFocused = false

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Text(item.text)
                .font(.body.weight(item.group == .attention ? .semibold : .regular))
                .fixedSize(horizontal: false, vertical: true)
            Text(ReminderRowText.detail(item))
                .font(.caption)
                .foregroundStyle(.secondary)
            if item.canMarkDone || item.canSnooze || item.canCancel {
                HStack(spacing: 10) {
                    if item.canMarkDone {
                        Button {
                            Task { await model.done(item) }
                        } label: {
                            Label("Done", systemImage: "checkmark")
                        }
                        .accessibilityIdentifier("reminder.done.\(item.id)")
                    }
                    if item.canSnooze {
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
                // Words as well as symbols, and each button its own natural size: a List row
                // otherwise draws a bordered Label as a bare, stretched symbol.
                .labelStyle(.titleAndIcon)
                .buttonStyle(.bordered)
                .controlSize(.small)
                .fixedSize(horizontal: false, vertical: true)
            }
        }
        .padding(.vertical, 2)
        .listRowBackground(isFocused ? Color.accentColor.opacity(0.12) : nil)
        .accessibilityElement(children: .contain)
        .id(item.id)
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
        let f = DateFormatter()
        f.locale = Locale(identifier: "en_GB")
        f.timeZone = zone
        f.dateFormat = "EEE d MMM HH:mm"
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

    @ViewBuilder
    private func section(_ title: String, _ rows: [ReminderListItem], empty: String) -> some View {
        Section(title) {
            if rows.isEmpty {
                Text(model.hasLoaded ? empty : "Loading…")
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
        NavigationStack {
            RemindersListView(model: model)
                .toolbar {
                    ToolbarItem(placement: .confirmationAction) {
                        Button("Done") {
                            model.presentsList = false
                            model.focusedReminderId = nil
                        }
                    }
                }
        }
        #if os(macOS)
        .frame(minWidth: 480, minHeight: 520)
        #endif
    }
}
