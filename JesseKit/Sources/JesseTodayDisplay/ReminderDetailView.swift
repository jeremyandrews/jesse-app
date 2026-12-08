import SwiftUI
import JesseAsk
import JesseNetworking

// ONE REMINDER (RM5), shared by the iPhone and the Mac: its text, its state, when it fired or
// fires next, how it repeats, its notes, a field to add one, the actions that apply, and
// Discuss. Opened by tapping a row in Needs attention or All reminders, and by tapping a
// reminder's notification. Nothing here changes a reminder's text or time.

/// The detail view for the reminder with `reminderId`, read live from the model so a press, a
/// note or a refresh redraws it.
public struct ReminderDetailView: View {
    @Bindable var model: RemindersModel
    let reminderId: String
    @State private var draft = ""
    @State private var isSending = false
    @Environment(\.reminderDiscussRequest) private var discuss

    public init(model: RemindersModel, reminderId: String) {
        self.model = model
        self.reminderId = reminderId
    }

    public var body: some View {
        Group {
            switch model.detailState(reminderId) {
            case .shown(let item):
                content(item)
            case .loading:
                ProgressView("Loading…")
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            case .failed:
                VStack(spacing: 12) {
                    Text("Couldn't load this reminder.")
                        .font(.callout)
                        .foregroundStyle(.secondary)
                    Button("Try again") { model.requestLoad() }
                        .buttonStyle(.bordered)
                        .accessibilityIdentifier("reminder.detail.retry")
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity)
            case .gone:
                Text("This reminder is no longer kept.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
                    .frame(maxWidth: .infinity, maxHeight: .infinity)
            }
        }
        .navigationTitle("Reminder")
        .accessibilityIdentifier("reminder.detail")
    }

    @ViewBuilder
    private func content(_ item: ReminderListItem) -> some View {
        List {
            if let notice = model.notice {
                ReminderNoticeRow(message: notice) { model.notice = nil }
            }
            Section {
                VStack(alignment: .leading, spacing: 8) {
                    Text(item.text)
                        .font(.title3.weight(.semibold))
                        .fixedSize(horizontal: false, vertical: true)
                        .textSelection(.enabled)
                    ForEach(ReminderDetailText.facts(item), id: \.self) { line in
                        Text(line)
                            .font(.callout)
                            .foregroundStyle(.secondary)
                    }
                }
                .padding(.vertical, 4)
                ReminderActionButtons(item: item, model: model, compact: false)
                if let discuss {
                    Button {
                        discuss(item)
                    } label: {
                        Label("Discuss with Jesse", systemImage: "bubble.left.and.bubble.right")
                    }
                    .buttonStyle(.borderedProminent)
                    .controlSize(.small)
                    .accessibilityIdentifier("reminder.discuss.\(item.id)")
                }
            }
            notesSection(item)
        }
        .refreshable { await model.load() }
    }

    @ViewBuilder
    private func notesSection(_ item: ReminderListItem) -> some View {
        let notes = model.notes(for: item)
        let pending = model.pendingNotes[item.id] ?? []
        Section {
            if notes.isEmpty && pending.isEmpty {
                Text("No notes yet. A thought, a follow up, or what you and Jesse decided.")
                    .font(.callout)
                    .foregroundStyle(.secondary)
            }
            ForEach(notes) { note in
                ReminderNoteRow(text: note.text,
                                byline: ReminderDetailText.byline(note, zone: item.timeZone),
                                isAgent: !note.isByUser)
                    .contextMenu {
                        if note.isByUser {
                            Button(role: .destructive) {
                                Task { await model.deleteNote(note, from: item) }
                            } label: {
                                Label("Delete note", systemImage: "trash")
                            }
                        }
                    }
                    .deleteDisabled(!note.isByUser)
            }
            .onDelete { offsets in
                let doomed = offsets.map { notes[$0] }.filter(\.isByUser)
                Task {
                    for note in doomed { await model.deleteNote(note, from: item) }
                }
            }
            ForEach(pending) { note in
                ReminderNoteRow(text: note.text,
                                byline: note.isQueued ? "You · not sent yet" : "You · sending…",
                                isAgent: false)
                    .opacity(0.7)
            }
            addNoteField(item)
        } header: {
            Text("Notes")
        }
    }

    @ViewBuilder
    private func addNoteField(_ item: ReminderListItem) -> some View {
        HStack(alignment: .bottom, spacing: 8) {
            TextField("Add a note", text: $draft, axis: .vertical)
                .lineLimit(1...5)
                .textFieldStyle(.roundedBorder)
                .accessibilityIdentifier("reminder.note.field")
                .onSubmit { send(item) }
            Button("Add") { send(item) }
                .buttonStyle(.bordered)
                .disabled(isSending || draft.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty)
                .accessibilityIdentifier("reminder.note.add")
        }
    }

    private func send(_ item: ReminderListItem) {
        let words = draft
        guard !words.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty, !isSending else { return }
        draft = ""
        isSending = true
        Task {
            let taken = await model.addNote(words, to: item)
            // Not taken: the words go back in the field rather than being lost, ahead of
            // anything typed while they were on their way.
            if !taken { draft = ReminderDetailText.restoredDraft(unsent: words, typedSince: draft) }
            isSending = false
        }
    }
}

/// One note: its words, then who wrote it and when.
struct ReminderNoteRow: View {
    let text: String
    let byline: String
    let isAgent: Bool

    var body: some View {
        VStack(alignment: .leading, spacing: 3) {
            Text(text)
                .font(.body)
                .fixedSize(horizontal: false, vertical: true)
                .textSelection(.enabled)
            Label(byline, systemImage: isAgent ? "sparkles" : "person")
                .font(.caption)
                .foregroundStyle(.secondary)
        }
        .padding(.vertical, 2)
        .accessibilityElement(children: .combine)
    }
}

/// The detail view's words. Pure, so the phrasing is testable.
public nonisolated enum ReminderDetailText {
    /// The lines under the reminder's text: its state, when it fired, when it fires next (or
    /// how it ended), and how it repeats.
    public static func facts(_ item: ReminderListItem) -> [String] {
        let zone = item.timeZone
        var out: [String] = []
        switch item.group {
        case .attention: out.append("Needs attention")
        case .upcoming: out.append(item.snoozedUntilUTC != nil ? "Snoozed" : "Upcoming")
        case .recent:
            switch item.state {
            case "cancelled": out.append("Cancelled")
            case "missed": out.append("Missed")
            default: out.append("Done")
            }
        }
        if let fired = item.lastFiredAt {
            out.append("Fired " + ReminderRowText.stamp(fired, zone))
        }
        if let next = item.nextFireUTC {
            out.append((item.snoozedUntilUTC == next ? "Snoozed until " : "Next ")
                       + ReminderRowText.stamp(next, zone))
        } else if item.group == .recent, let closed = item.closedAt {
            out.append("Closed " + ReminderRowText.stamp(closed, zone))
        }
        out.append(item.recurrence?.summary ?? "Once")
        return out
    }

    /// The add-note field after a note did not go through: its words back, and below them
    /// whatever was typed while it was being sent, so neither is lost.
    public static func restoredDraft(unsent: String, typedSince: String) -> String {
        let typed = typedSince.trimmingCharacters(in: .whitespacesAndNewlines)
        return typed.isEmpty ? unsent : unsent + "\n" + typedSince
    }

    /// "You · Tue 8 Dec 09:00" or "Jesse · Tue 8 Dec 09:00".
    public static func byline(_ note: ReminderNote, zone: TimeZone) -> String {
        let who = note.isByUser ? "You" : "Jesse"
        guard let at = note.at else { return who }
        return who + " · " + ReminderRowText.stamp(at, zone)
    }
}

// MARK: - Discuss

/// What a shell does when Discuss is pressed on a reminder: stage (or resume) the
/// conversation through its own Ask opener, and hand back the view to present. The shells own
/// the conversation store, the coordinator and the thread view; this package only presents
/// what they return, over whatever is on screen.
public struct ReminderDiscussAction {
    let open: @MainActor (AskContext, _ dismiss: @escaping @MainActor () -> Void) -> ReminderDiscussion

    public init(_ open: @escaping @MainActor (AskContext, _ dismiss: @escaping @MainActor () -> Void)
                    -> ReminderDiscussion) {
        self.open = open
    }
}

/// One open discussion: the conversation's view, and what to do when it is dismissed (drop
/// the context of a staged conversation that was never sent).
public struct ReminderDiscussion: Identifiable {
    public let id: UUID
    let content: AnyView
    let onDismiss: @MainActor () -> Void

    public init(id: UUID, content: AnyView, onDismiss: @escaping @MainActor () -> Void = {}) {
        self.id = id
        self.content = content
        self.onDismiss = onDismiss
    }
}

private struct ReminderDiscussKey: EnvironmentKey {
    nonisolated(unsafe) static let defaultValue: ReminderDiscussAction? = nil
}

private struct ReminderDiscussRequestKey: EnvironmentKey {
    static let defaultValue: (@MainActor (ReminderListItem) -> Void)? = nil
}

public extension EnvironmentValues {
    /// The shell's Discuss: how a reminder's conversation is opened. `nil` (a preview, a
    /// test, a shell without it) shows no Discuss anywhere.
    var reminderDiscuss: ReminderDiscussAction? {
        get { self[ReminderDiscussKey.self] }
        set { self[ReminderDiscussKey.self] = newValue }
    }
}

extension EnvironmentValues {
    /// What a row's or the detail view's Discuss calls: set by the nearest presenter, so the
    /// conversation opens over the screen it was pressed on.
    var reminderDiscussRequest: (@MainActor (ReminderListItem) -> Void)? {
        get { self[ReminderDiscussRequestKey.self] }
        set { self[ReminderDiscussRequestKey.self] = newValue }
    }
}

/// Presents Discuss's conversation over the view it is attached to.
struct ReminderDiscussPresenter: ViewModifier {
    @Bindable var model: RemindersModel
    @Environment(\.reminderDiscuss) private var action
    @State private var current: ReminderDiscussion?
    @State private var dismissPresented: (@MainActor () -> Void)?

    func body(content: Content) -> some View {
        content
            .environment(\.reminderDiscussRequest, request)
            .sheet(item: $current, onDismiss: dismissed) { discussion in
                discussion.content
            }
    }

    private var request: (@MainActor (ReminderListItem) -> Void)? {
        guard let action else { return nil }
        let model = self.model
        let present: @MainActor (ReminderDiscussion) -> Void = { discussion in
            dismissPresented = discussion.onDismiss
            current = discussion
        }
        let close: @MainActor () -> Void = { current = nil }
        return { item in
            present(action.open(model.discussContext(for: item), close))
        }
    }

    private func dismissed() {
        dismissPresented?()
        dismissPresented = nil
    }
}

extension View {
    /// Present Discuss's conversations over this view.
    func reminderDiscussPresenter(model: RemindersModel) -> some View {
        modifier(ReminderDiscussPresenter(model: model))
    }
}

public extension RemindersModel {
    /// The `AskContext` Discuss opens for `item`: the reminder as listed, its notes (minus
    /// any deleted here) and any written here and not yet sent.
    func discussContext(for item: ReminderListItem) -> AskContext {
        ReminderAsk.context(for: item, notes: notes(for: item),
                            pending: pendingNotes[item.id] ?? [])
    }
}
