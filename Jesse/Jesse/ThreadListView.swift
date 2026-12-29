import SwiftUI
import JesseOps
import SwiftData
import JesseCore
import JesseConversations
import JesseSearch
import JesseSpeech

// Root screen: the list of conversations, newest first. Tapping one opens it;
// `+` starts a fresh one. Starting several and letting them run at once is just
// "compose, swipe back, compose again" — nothing blocks.
struct ThreadListView: View {
    @Environment(\.modelContext) private var context
    @Environment(RunCoordinator.self) private var coordinator
    @Query(sort: \JesseThread.updatedAt, order: .reverse) private var threads: [JesseThread]
    // Every persisted outbox record; used only to badge rows with an undelivered
    // (`.failed`) message. Small and observed, so a badge appears/clears live.
    @Query private var outbox: [OutboxItem]

    @Binding var path: [JesseThread]
    @Binding var config: JesseConfig
    @Binding var showSettings: Bool
    // Set alongside `showSettings` by the first-run pairing CTA so Settings opens
    // straight to the Scan-to-pair sheet; the gear button leaves it false.
    @Binding var pairViaScanner: Bool
    // The selected conversation, bridged to the root navigation: the visible
    // conversation is always `path.last`. On iPad/regular width it drives the detail
    // column of the `NavigationSplitView`; on iPhone/compact the row's `NavigationLink`
    // still owns the push, so this just tracks the current thread and changes nothing
    // about that behavior.
    //
    // DERIVED HERE, from `path`, and not handed in. It used to be a closure `Binding`
    // built in `ContentView`'s body, which is a NEW value on every render that SwiftUI
    // cannot compare, so every rebuild of the Chats tab re-ran this whole list (its
    // layout, every folder summary, every row) even when nothing in it had changed.
    // `$path` is a binding to `ContentView`'s own state, the same location every time.
    private var selection: Binding<JesseThread?> {
        Binding(get: { path.last },
                set: { path = $0.map { [$0] } ?? [] })
    }
    // When true, a "can't reach the bridge" banner sits atop the list so the phone
    // signals offline before the user composes — mirroring the watch's `.queued`
    // state. The reachability probe lives in `ContentView`; the decision is the
    // pure `shouldShowOfflineBanner`.
    var showOfflineBanner = false
    /// A tapped notification's chat is on its way from the bridge.
    var isOpeningTap = false

    // Which scope the list is showing, remembered across launches. All is the
    // default; Favorites narrows to starred threads; Watch narrows to threads
    // relayed from an Apple Watch; Auto narrows to the turns this iPhone fired by
    // itself when a weigh-in or workout landed in Apple Health; Archived shows only
    // conversations the user has hidden from the main list (and is the one place to
    // restore them). Stored as the raw string so it lightweight-adds over the old
    // boolean-favorites default (an unknown value reads as `.all`).
    enum ListScope: String, CaseIterable {
        case all, favorites, watch, auto, archived
        var label: String {
            switch self {
            case .all: return "All"
            case .favorites: return "Favorites"
            case .watch: return "Watch"
            case .auto: return "Auto"
            case .archived: return "Archived"
            }
        }

        /// The origin filter this scope maps to — one definition, so the view and the
        /// tests that mirror its layout cannot disagree about it.
        var originScope: ThreadOriginScope {
            switch self {
            case .watch: return .watch
            case .auto: return .automatic
            case .all, .favorites, .archived: return .all
            }
        }
    }
    @AppStorage("threadListScope") private var scopeRaw = ListScope.all.rawValue
    // The last diet day the health new-day refresh ran from this device — written here only
    // when the morning routine folds that refresh in. See `HealthNewDay.lastFiredDayKey`.
    @AppStorage(HealthNewDay.lastFiredDayKey) private var healthNewDayLastFiredDay = ""
    private var scope: ListScope { ListScope(rawValue: scopeRaw) ?? .all }

    /// The orthogonal filters the current scope maps to, so the pure
    /// `threadListLayout` and the empty-state checks stay expressed in the same
    /// favorites/origin/archived terms. Archived is its own flat view; every other
    /// scope excludes archived threads (archiving is local-first, converged across
    /// devices by the bridge flags).
    private var favoritesOnly: Bool { scope == .favorites }
    private var originScope: ThreadOriginScope { scope.originScope }
    private var archivedOnly: Bool { scope == .archived }

    /// Thread ids with at least one undelivered (`.failed`) outbox message — drives
    /// the small orange badge on those rows.
    private var threadsWithFailedOutbox: Set<UUID> {
        Log.nav.interval("failedOutboxSet") {
            Set(outbox.filter { $0.state == .failed }.map(\.threadID))
        }
    }

    // Whether the on-device query-expansion tier is enabled (Settings toggle,
    // default ON). Off → no `expand` calls, pure Tier-1 multi-token search.
    @AppStorage("searchExpansionEnabled") private var searchExpansionEnabled = true

    // Live search text. Not persisted — a fresh launch starts with the full list.
    @State private var searchText = ""

    @State private var confirmMorningRoutine = false
    // The last local day (`yyyy-MM-dd`) this device fired the morning routine, shared
    // by key with the Mac. It changes the confirmation's WORDING and nothing else:
    // start of day may equally have run from the other device or from a scheduled task,
    // which this app cannot see, so a second run for a delta stays one tap away.
    @AppStorage(MorningRoutine.lastFiredDayKey) private var morningRoutineLastFiredDay = ""

    // Orchestrates search: the debounced pass over the index, off the main actor, and
    // the on-device expansion tier on top (gate / cache / cancel). Injects the
    // FoundationModels-backed expander in production; degrades to the typed query
    // alone when the model is unavailable or disabled. Its index is attached on appear,
    // once the store is known.
    @State private var searchModel = ThreadSearchModel(expander: FoundationModelExpander())
    // Prewarm the model once per search session, reset when the query clears.
    @State private var didPrewarm = false

    // Which month folders the user has opened, keyed by section identity. Month
    // folders default collapsed (absent here); day sections never fold. Reset on
    // launch, so old history opens closed every time.
    @State private var expandedFolders: Set<ThreadSection> = []

    /// The list's layout and folder headers, computed once per change to what they are
    /// built from rather than once per body evaluation. See `ThreadListLayoutCache`.
    @State private var layoutCache = ThreadListLayoutCache()

    /// Whether the launch sweep of abandoned conversations has run (see `pruneEmpty`).
    @State private var sweptAtLaunch = false

    /// Threads the active scope shows, before search. The All view keeps date order
    /// untouched; Favorites narrows to starred threads; Watch narrows to
    /// watch-relayed threads; Archived narrows to hidden threads. Every non-archived
    /// scope excludes archived threads (the archive filter runs first, mirroring the
    /// shared `threadListLayout`). The filters stack so the empty-state checks below
    /// see exactly what the layout will.
    private var visible: [JesseThread] {
        let archiveScoped = threads.filter { archivedOnly ? $0.isArchived : !$0.isArchived }
        return (favoritesOnly ? archiveScoped.filter(\.isFavorite) : archiveScoped)
            .filter { threadMatchesOrigin($0, scope: originScope) }
    }

    /// Whether search is active (the typed query is non-blank).
    private var searchActive: Bool {
        !searchText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    /// The settled search answer, once the first pass for this search has landed.
    /// Until then (and while idle) the list shows its ordinary layout. Matching never
    /// happens here: the pass ran off the main actor in `ThreadSearchIndex`, and this
    /// only narrows its ranked hits to the scope.
    private var searchRows: [(thread: JesseThread, hit: ThreadSearchHit)]? {
        let result = searchModel.result
        guard searchActive, result.isActive else { return nil }
        return threadSearchLayout(threads, result: result, favoritesOnly: favoritesOnly,
                                  originScope: originScope, archivedOnly: archivedOnly)
    }

    var body: some View {
        let _ = RenderProbe.body("ThreadListView")
        VStack(spacing: 0) {
            // The away banner sits ABOVE the offline one, and the order is deliberate: being
            // away is a standing fact about how the bridge is reading dates, while being
            // offline is about this moment. It renders nothing at all while the profile is
            // home, which is nearly always.
            AwayProfileBanner(configuration: ConfigStore.opsConfiguration())
            if showOfflineBanner {
                offlineBanner
            }
            if isOpeningTap {
                quietLine(Self.openingChatText)
            }
            if coordinator.chatsLoadFailed {
                quietLine(Self.loadFailedText)
            }
            // Only meaningful once there's at least one conversation to filter.
            if !threads.isEmpty {
                Picker("Filter", selection: $scopeRaw) {
                    ForEach(ListScope.allCases, id: \.rawValue) { scope in
                        Text(scope.label).tag(scope.rawValue)
                    }
                }
                .pickerStyle(.segmented)
                .padding(.horizontal)
                .padding(.bottom, 8)
            }
            // When the on-device tier widens the search, explain the extra rows:
            // a related conversation containing none of the typed words is here
            // because of these alternate terms; while the model works, say so.
            SearchExpansionCaption(model: searchModel, searchActive: searchActive)
                .padding(.horizontal)
                .padding(.bottom, searchActive ? 6 : 0)
            content
                .refreshable { await coordinator.refreshSessions(context: context) }
        }
        .modifier(searchDriving)
        .navigationTitle("Jesse")
        // DECLARATION ORDER IS LEFT-TO-RIGHT, and the trailing items are ordered by how
        // often they are tapped: the most-used sits farthest right, nearest the thumb.
        // New conversation is the most-tapped action on this screen, so it is declared
        // LAST; the morning routine fires once a day and moves inward. See README,
        // "UI conventions". A new button is inserted at its frequency position rather
        // than appended to whichever end is convenient.
        .toolbar {
            // The morning routine, as a button: the greeting Jeremy types by hand every
            // morning to start it. A plain `ToolbarItem` at `.topBarTrailing`, never
            // `.secondaryAction`, and never inside a conditional — that combination is
            // how the Health tab's "Start new day" shipped as an inert ellipsis while CI
            // stayed green (UIKit collapses secondary items into a "More" overflow, and
            // an overflow item declared in a conditional gets an empty menu it won't
            // present). A UI test asserts this one is a real navigation-bar button.
            //
            // `cup.and.saucer` rather than a third sun. `sun.horizon` is already the
            // Health tab's "Start new day" AND the day screen's "the morning routine has
            // not run yet" empty state, and `sunrise` is the Today tab's icon — visible
            // in the tab bar at the same moment as this button. One glyph shape carrying
            // three different claims on one screen is not a glyph, it is a guess.
            //
            // It is also the screen's one heavy action (minutes of work, rewrites the day
            // file), which is the second reason it is not the rightmost item: the
            // rightmost slot is where a mis-tap lands.
            ToolbarItem(placement: .topBarTrailing) {
                Button { confirmMorningRoutine = true } label: {
                    Image(systemName: "cup.and.saucer")
                }
                .accessibilityLabel(MorningRoutine.dialogTitle)
                // NOT gated on `config.isConfigured`, deliberately. This view has no
                // disabled-while-unpaired condition to match: the compose button beside
                // it is ungated too, and the way this screen handles an unpaired user is
                // the `pairBridge` empty state that replaces the list with a Scan-to-pair
                // CTA. Disabling only this one button would be a new rule invented for
                // one item, and it would present a dead control on the very screen that
                // is already explaining how to pair. An unpaired tap ends the same way an
                // unpaired compose-and-send does: a thread with an error on it.
                // (The Mac's copy of this button IS disabled, because New Chat next to it
                // is — same principle, opposite answer, because the neighbours differ.)
            }
            ToolbarItem(placement: .topBarTrailing) {
                Button(action: newThread) { Image(systemName: "square.and.pencil") }
                    .accessibilityLabel("New conversation")
            }
            ToolbarItem(placement: .topBarLeading) {
                Button { showSettings = true } label: { Image(systemName: "gearshape") }
                    .accessibilityLabel("Settings")
            }
        }
        // A tap starts a routine that runs for minutes, so confirm first. The leading
        // action is start-of-day alone, which is the common case and reads as the
        // default; folding in the health and diet refresh is the explicit second choice.
        .confirmationDialog(MorningRoutine.dialogTitle, isPresented: $confirmMorningRoutine) {
            Button(MorningRoutine.startAction) { startMorningRoutine(includeHealth: false) }
            Button(MorningRoutine.includeHealthAction) { startMorningRoutine(includeHealth: true) }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text(MorningRoutine.confirmationMessage(lastFiredDay: morningRoutineLastFiredDay.isEmpty
                                                        ? nil : morningRoutineLastFiredDay,
                                                    now: .now))
        }
        // ONCE PER LAUNCH on appear, to sweep anything an earlier launch left behind, and
        // not on every return to this tab: a tab switch or a pop leaves no new empty
        // conversation that a departure below does not already judge.
        .onAppear {
            guard !sweptAtLaunch else { return }
            sweptAtLaunch = true
            pruneEmpty()
        }
        // …and when a composer is LEFT, which is the one moment an abandoned `+`-then-back
        // becomes reapable. On a pop this list can appear before the popped composer's
        // departure lands; this is where it is judged, after the draft is known. See
        // `mayReap`.
        .onReceive(NotificationCenter.default.publisher(for: ComposerDrafts.composerLeft)) { _ in
            pruneEmpty()
        }
    }

    /// The search field and everything that drives the search model from it. A
    /// modifier of its own so `body` stays within what the type checker can solve.
    private var searchDriving: SearchFieldDriving {
        SearchFieldDriving(text: $searchText,
                           threadCount: threads.count, newestStamp: threads.first?.updatedAt,
                           expansionEnabled: searchExpansionEnabled,
                           onFocus: prepareSearch,
                           onQuery: driveSearchExpansion(for:),
                           onThreadsChanged: { searchModel.threadsChanged(threads) })
    }

    /// The bar's sentence. It promises nothing about delivery: a lookup this iPhone can
    /// answer from the vault is answered at once, and only the rest wait for Jesse.
    static let offlineBannerText = "Can't reach Jesse. Check that your Mac is on and connected."

    static let loadFailedText = "Could not load new chats. Pull to try again."
    static let openingChatText = "Opening the chat…"

    /// One line of status above the list, quieter than the offline banner: the chats that are
    /// here still work.
    private func quietLine(_ text: String) -> some View {
        Text(text)
            .font(.caption)
            .foregroundStyle(.secondary)
            .fixedSize(horizontal: false, vertical: true)
            .frame(maxWidth: .infinity, alignment: .leading)
            .padding(.horizontal)
            .padding(.vertical, 6)
    }

    /// An empty state that can still be pulled to refresh, which needs something that scrolls.
    private func pullable<Content: View>(@ViewBuilder _ empty: () -> Content) -> some View {
        ScrollView {
            empty().containerRelativeFrame([.horizontal, .vertical])
        }
    }

    /// "Can't reach the bridge" bar atop the list — the phone's echo of the watch's
    /// `.queued` state, warning offline before the user composes. Warning-orange to
    /// match the recoverable-error styling in the transcript.
    private var offlineBanner: some View {
        HStack(spacing: 6) {
            Image(systemName: "wifi.slash")
            Text(Self.offlineBannerText)
                .fixedSize(horizontal: false, vertical: true)
            Spacer(minLength: 0)
        }
        .font(.caption)
        .foregroundStyle(.orange)
        .frame(maxWidth: .infinity, alignment: .leading)
        .padding(.horizontal)
        .padding(.vertical, 8)
        .background(.orange.opacity(0.12))
    }

    @ViewBuilder
    private var content: some View {
        if threads.isEmpty {
            // First-run gate: an unpaired user's first send would just error, so
            // steer them to pairing instead of "Tap + to start". The decision is
            // the pure, unit-tested `threadListEmptyState(for:)`.
            switch threadListEmptyState(for: config) {
            case .pairBridge:
                ContentUnavailableView {
                    Label("Pair with Jesse", systemImage: "qrcode.viewfinder")
                } description: {
                    Text("Scan the pairing code Jesse shows on your Mac when it starts.")
                } actions: {
                    Button {
                        pairViaScanner = true
                        showSettings = true
                    } label: {
                        Label("Scan to pair", systemImage: "qrcode.viewfinder")
                    }
                    .buttonStyle(.borderedProminent)
                }
            case .noConversations:
                pullable {
                    // "None yet" is a claim about the bridge, so only a list that loaded makes it.
                    if coordinator.isLoadingChats {
                        ProgressView("Loading chats…")
                    } else if coordinator.chatsLoadFailed {
                        ContentUnavailableView("Chats not loaded",
                                               systemImage: "bubble.left.and.bubble.right")
                    } else {
                        ContentUnavailableView {
                            Label("No conversations yet", systemImage: "bubble.left.and.bubble.right")
                        } description: {
                            Text("Tap + to start one.")
                        }
                    }
                }
            }
        } else if visible.isEmpty {
            // A scope filter is on but nothing matches it yet. The picker above
            // stays visible so you can switch back to All.
            pullable {
                switch scope {
                case .watch:
                    ContentUnavailableView {
                        Label("No watch conversations yet", systemImage: "applewatch")
                    } description: {
                        Text("Messages you send from your Apple Watch appear here.")
                    }
                case .auto:
                    ContentUnavailableView {
                        Label("No automatic conversations yet", systemImage: "bolt.heart")
                    } description: {
                        Text("When a new weigh-in or workout reaches Apple Health, the conversation that logs it appears here.")
                    }
                case .archived:
                    ContentUnavailableView {
                        Label("No archived conversations", systemImage: "archivebox")
                    } description: {
                        Text("Swipe a conversation and tap Archive to hide it from your list. It stays here until you restore it.")
                    }
                default:
                    ContentUnavailableView {
                        Label("No favorites yet", systemImage: "star")
                    } description: {
                        Text("Swipe a conversation and tap Favorite to star it.")
                    }
                }
            }
        } else if let found = searchRows {
            if found.isEmpty {
                // The settled search found nothing in this tab, neither the typed
                // query nor any expansion term. Clearing the query restores the list.
                ContentUnavailableView.search(text: searchText)
            } else {
                // A search: one flat list in rank order (title hits, body hits, then
                // expansion only hits, each newest first), snippets on visible rows.
                List(selection: selection) {
                    rows(found.map(\.thread),
                         hits: Dictionary(found.map { ($0.thread.id, $0.hit) },
                                          uniquingKeysWith: { a, _ in a }),
                         result: searchModel.result)
                }
            }
        } else {
            List(selection: selection) {
                switch layout {
                case .flat(let threads):
                    // Favorites tab: one flat, newest-first list, no folder chrome.
                    rows(threads)
                case .sectioned(let sections):
                    ForEach(sections) { rendered in
                        if rendered.isFolder {
                            folderSection(rendered)
                        } else {
                            // Loose day rows: today / yesterday / the one weekday.
                            Section(rendered.section.title()) {
                                rows(rendered.threads)
                            }
                        }
                    }
                }
            }
        }
    }

    /// A month bucket as a collapsible folder. Rendered as a `DisclosureGroup`
    /// (not a bare `Section(isExpanded:)`, whose header isn't tappable in this
    /// grouped list style — that was the dead-tap bug) so it has a built-in,
    /// reliably-tappable disclosure chevron that reflects the open/closed state.
    /// Collapsed by default; collapsed hides the member rows entirely. The header
    /// reads as a light grouped container (a folder glyph + month name + the
    /// deterministic count/date-range summary), not a flat dark section bar.
    @ViewBuilder
    private func folderSection(_ rendered: RenderedThreadSection) -> some View {
        let header = layoutCache.header(for: rendered) {
            Log.nav.interval("folderSummary") {
                folderHeader(for: rendered, calendar: .current, locale: .current)
            }
        }
        Section {
            DisclosureGroup(isExpanded: folderBinding(for: rendered)) {
                rows(rendered.threads)
            } label: {
                HStack(spacing: 8) {
                    Image(systemName: "folder")
                        .foregroundStyle(.tint)
                        .imageScale(.medium)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(header.title)
                            .font(.headline)
                        Text(header.summary)
                            .font(.caption)
                            .foregroundStyle(.secondary)
                    }
                }
                .padding(.vertical, 4)
                .accessibilityElement(children: .combine)
                .accessibilityLabel("\(header.title), \(header.summary)")
            }
        }
    }

    /// The shared row list for a set of threads — used by the flat Favorites list, each
    /// date section and the search results, so swipe-to-favorite and delete behave the
    /// same everywhere.
    @ViewBuilder
    private func rows(_ threads: [JesseThread],
                      hits: [UUID: ThreadSearchHit] = [:],
                      result: ThreadSearchResult = .inactive) -> some View {
        // Once per list of rows, not once per row: the rows' closures below run lazily, one
        // per visible row, and each used to rebuild this set from the whole outbox.
        let failed = threadsWithFailedOutbox
        ForEach(threads) { thread in
            NavigationLink(value: thread) {
                // A search hit ONLY while searching, so the row shows its matched
                // snippet second line during search and reverts to title+time when
                // idle (the search-only exception to #22).
                ThreadRow(thread: thread,
                          running: coordinator.isRunning(thread.id),
                          hasFailedOutbox: failed.contains(thread.id),
                          searchHit: hits[thread.id],
                          searchQueries: hits[thread.id].map(result.queries(for:)) ?? [])
            }
            // Lazily mint/refresh this visible row's AI title. Idempotent and
            // non-blocking: it no-ops when the cached title is current or a
            // generation is already running, and degrades to the derived title
            // when the bridge has no /jesse/title.
            .onAppear { coordinator.ensureTitle(for: thread, context: context) }
            .swipeActions(edge: .leading) {
                Button { toggleFavorite(thread) } label: {
                    Label(thread.isFavorite ? "Unfavorite" : "Favorite",
                          systemImage: thread.isFavorite ? "star.slash" : "star")
                }
                .tint(.yellow)
                // Archive / Unarchive. Hides the thread from All / Favorites / Watch
                // (or restores it from Archived) without touching deletion: the
                // thread and its turns stay put. Local-first, converged across devices.
                Button { toggleArchived(thread) } label: {
                    Label(thread.isArchived ? "Unarchive" : "Archive",
                          systemImage: thread.isArchived ? "tray.and.arrow.up" : "archivebox")
                }
                .tint(.indigo)
                // DECLARED LAST, deliberately. A FULL swipe fires the FIRST leading
                // action, and that has been Favorite since this list existed — putting
                // read/unread ahead of it would silently retrain a gesture people use
                // every day. Adding it at the end leaves the full swipe exactly as it was.
                Button { toggleRead(thread) } label: {
                    Label(thread.hasUnreadReply ? "Mark as Read" : "Mark as Unread",
                          systemImage: thread.hasUnreadReply ? "envelope.open" : "envelope.badge")
                }
                .tint(.blue)
            }
            .contextMenu {
                Button { toggleFavorite(thread) } label: {
                    Label(thread.isFavorite ? "Unfavorite" : "Favorite",
                          systemImage: thread.isFavorite ? "star.slash" : "star")
                }
                Button { toggleArchived(thread) } label: {
                    Label(thread.isArchived ? "Unarchive" : "Archive",
                          systemImage: thread.isArchived ? "tray.and.arrow.up" : "archivebox")
                }
                Button { toggleRead(thread) } label: {
                    Label(thread.hasUnreadReply ? "Mark as Read" : "Mark as Unread",
                          systemImage: thread.hasUnreadReply ? "envelope.open" : "envelope.badge")
                }
            }
        }
        .onDelete { delete($0, in: threads) }
    }

    /// Binding a collapsible `Section` reads for its expanded state. The getter
    /// reflects the resolved layout (so an active search shows folders open); the
    /// setter records the user's manual toggle in `expandedFolders`.
    private func folderBinding(for rendered: RenderedThreadSection) -> Binding<Bool> {
        Binding(
            get: { rendered.isExpanded },
            // Route the toggle through the pure `foldersAfterToggling` so the tap
            // behavior is exactly what the unit tests pin. `open` is what the
            // disclosure control wants; flip membership only when it actually
            // differs from the current state.
            set: { open in
                if open != rendered.isExpanded {
                    expandedFolders = foldersAfterToggling(rendered.section, in: expandedFolders)
                }
            })
    }

    private func toggleFavorite(_ thread: JesseThread) {
        thread.toggleFavorite()
        do {
            try context.save()
        } catch {
            Log.run.error("favorite toggle save failed: \(error.localizedDescription)")
        }
        // Best-effort mirror of the local change to the bridge so the Mac converges.
        // Never blocks the toggle and never surfaces an error; self-healing via the next
        // sessions-sync reconcile if it fails (see RunCoordinator.pushFavoriteChange).
        coordinator.pushFavoriteChange(for: thread)
    }

    /// Archive or restore a conversation. Local-first: it flips `isArchived`
    /// (stamping/clearing `archivedAt`) so the shared `threadListLayout` hides or
    /// re-shows the row, then best-effort mirrors the change to the bridge so the other
    /// device converges. Distinct from deletion: no turns are removed and nothing is
    /// enqueued for remote reclamation.
    private func toggleArchived(_ thread: JesseThread) {
        thread.toggleArchived()
        do {
            try context.save()
        } catch {
            Log.run.error("archive toggle save failed: \(error.localizedDescription)")
        }
        coordinator.pushArchivedChange(for: thread)
    }

    /// Flip this conversation's read state by hand: an unread one is marked read, a read
    /// one is marked unread (`readThroughMs` back to 0, so any reply at all shows a dot
    /// again). Local-first, then best-effort mirrored so the Mac converges.
    ///
    /// This is the ONE place a conversation is read without being on screen, and that is
    /// the point: it is an explicit instruction, not an inference from where the user is
    /// looking.
    private func toggleRead(_ thread: JesseThread) {
        let nowMs = JesseThread.unixMillis(.now)
        let changed = thread.hasUnreadReply ? thread.markRead(nowMs: nowMs)
                                            : thread.markUnread(nowMs: nowMs)
        guard changed else { return }
        do {
            try context.save()
        } catch {
            Log.run.error("read toggle save failed: \(error.localizedDescription)")
        }
        coordinator.pushReadChange(for: thread)
    }

    /// Fire the morning routine and OPEN the conversation it runs in.
    ///
    /// Deliberately unlike the Health tab's button, which fires and returns: that one's
    /// output is a repainted dashboard the user is already looking at, whereas this
    /// one's output IS the conversation — a long briefing Jeremy reads and then answers
    /// in place. So this pushes the thread with the turn already running, exactly as
    /// `newThread()` pushes an empty one.
    private func startMorningRoutine(includeHealth: Bool) {
        // Insert before appending to `path`, for the reason `newThread()` documents: a
        // not-yet-inserted model's id changes on insert, which confuses the navigation
        // path. Tell, like every other fixed prompt in the app — this is an instruction
        // that does a large amount of work, not a question.
        let thread = JesseThread(mode: .tell)
        context.insert(thread)
        coordinator.send(thread: thread,
                         text: MorningRoutine.prompt(now: .now, includeHealthNewDay: includeHealth),
                         voice: false, context: context, sentFor: PromptSender.morningRoutine)
        path.append(thread)
        morningRoutineLastFiredDay = MorningRoutine.dayStamp(.now)
        // Folding the health refresh in IS the Health tab's new-day refresh, so record it
        // against the same diet day: a weigh-in landing after this must not roll the diet
        // dashboard over a second time.
        if includeHealth { healthNewDayLastFiredDay = DietDay.stamp(for: .now) }
    }

    private func newThread() {
        Log.nav.interval("newThread") { insertNewThread() }
    }

    private func insertNewThread() {
        // Insert before pushing so the thread's identity is stable across the
        // first send (a not-yet-inserted model's id changes on insert, which
        // would confuse the navigation path). Abandoned empties — opened via +
        // but never sent to — are reaped by `pruneEmpty` on return.
        let thread = JesseThread(mode: .ask)
        context.insert(thread)
        path.append(thread)
    }

    /// The list's presentation when not searching: flat for the Favorites tab,
    /// date-sectioned with collapsible month folders for All. Pure `threadListLayout`
    /// does the grouping/folding; `now` is read once here so every thread is classified
    /// against the same instant. A search never comes through here: its ranked list is
    /// `searchRows`.
    private var layout: ThreadListLayout {
        layoutCache.layout(for: threads, scope: scopeRaw, expanded: expandedFolders) {
            Log.nav.interval("threadListLayout") {
                threadListLayout(threads,
                                 favoritesOnly: favoritesOnly,
                                 originScope: originScope,
                                 archivedOnly: archivedOnly,
                                 searchQueries: [],
                                 expanded: expandedFolders,
                                 now: Date.now,
                                 calendar: .current)
            }
        }
    }

    /// Give the search model its index and build it in the background, once the field
    /// gains focus (or the first keystroke lands), and warm the on-device model.
    private func prepareSearch() {
        searchModel.attach(context.container)
        searchModel.prepare(threads)
        if searchExpansionEnabled && !didPrewarm {
            searchModel.prewarm()
            didPrewarm = true
        }
    }

    /// Feed the live query into the search model. Cheap on every keystroke: the model
    /// debounces, runs the pass off the main actor, and gates, caches and cancels the
    /// expansion tier. With the tier off in Settings the pass still runs, on the typed
    /// query alone, and the expander is never called.
    private func driveSearchExpansion(for query: String) {
        // Keep the model's master switch in sync with Settings; off drops any terms.
        searchModel.isEnabled = searchExpansionEnabled
        if query.isEmpty {
            didPrewarm = false
        } else {
            prepareSearch()
        }
        searchModel.update(query: query, threads: threads)
    }

    private func delete(_ offsets: IndexSet, in sectionThreads: [JesseThread]) {
        for index in offsets {
            let thread = sectionThreads[index]
            coordinator.cancel(thread.id)
            // If the thread had a bridge session, durably enqueue its remote deletion
            // (DELETE /jesse/session/{id}) BEFORE the local delete reads it — the
            // local SwiftData delete stays instant; the remote reclaim is best-effort
            // and retried on the next foreground if the laptop is asleep now.
            if let sessionId = thread.sessionId, !sessionId.isEmpty {
                coordinator.enqueueSessionDeletion(sessionId)
            }
            // The draft lives outside the object graph, so it no longer cascades with the
            // row — say so here. `ComposerDraftStore.sweep` at launch is the backstop for
            // any path that forgets.
            ComposerDraftStore.shared.delete(thread.id)
            context.delete(thread)
        }
        do {
            try context.save()
        } catch {
            Log.run.error("thread delete save failed: \(error.localizedDescription)")
        }
    }

    /// Drop threads that were opened but never sent to (no turns) so the list
    /// doesn't accumulate empties from `+`-then-back. Scoped to purely-local threads
    /// (no `sessionId`): an adopted stub (started on the Mac) carries a `sessionId` but
    /// has no turns until it hydrates on open, so it must be preserved, not pruned.
    ///
    /// An UNSENT DRAFT also preserves a thread. A turn-less conversation someone has typed
    /// a message into is not an abandoned `+`-then-back, and reaping it would be exactly
    /// the loss the durable draft exists to prevent — the user would come back to find both
    /// the message and the conversation gone. A draft the user deliberately EMPTIED does
    /// not count (`ComposerDraftStore.hasDraft` is false for `""`), so an emptied composer
    /// leaves the thread as reapable as it ever was. Answering that question also no longer
    /// faults a to-many relationship for every thread in the list: an id with no stored
    /// draft is answered from a set in memory.
    ///
    /// AND AN OPEN COMPOSER PRESERVES A THREAD, which is the half App 1.0 (132) was missing.
    /// Since 132 a draft exists only once its composer is LEFT, and nothing orders a pop's
    /// `onAppear` here after the popped composer's `onDisappear`. When this ran first, the
    /// conversation just typed into still read as empty and was deleted out from under the
    /// text about to be captured (`ComposerDraftUITests.testDeliberatelyEmptyingThe
    /// ComposerPersistsAsEmpty` lost that race on hosted CI). `mayReap` is false for a
    /// conversation whose composer has not left yet, and the departure's
    /// `ComposerDrafts.composerLeft` runs this again the moment the answer is known.
    ///
    /// The SELECTED conversation is never reaped either. A departure is not always a
    /// leaving: a tab switch fires the composer's `onDisappear` (and so `composerLeft`)
    /// while the conversation stays on screen in the hidden tab, where it is `path.last`.
    /// A real pop has already emptied `path` by the time the departure lands, so the
    /// conversation the user just left is judged, and the one they are still in is not.
    private func pruneEmpty() {
        Log.nav.interval("pruneEmpty") { pruneEmptyNow() }
    }

    private func pruneEmptyNow() {
        let onScreen = path.last?.id
        EmptyConversations.reap(in: context) { id in
            id == onScreen
                || !ComposerDraftStore.shared.mayReap(id)
                || coordinator.isRunning(id)
                || RecordingRunService.shared.runs.isInFlight(id)
        }
    }
}

/// The Chats list's layout (`threadListLayout`) and its folder headers, kept from one body
/// evaluation to the next until something they are built from changes.
///
/// WHY. At 1,000 conversations the layout is about 9 ms and the folder headers about 10 ms
/// (each walks its month's conversations for a count and a date range), and the list's body
/// runs on far more than data changes: a push or a pop moves `path`, which the list's
/// selection reads. Each of those paid the whole layout again for the same answer.
///
/// WHAT INVALIDATES IT, which is everything the layout reads:
///  * a save that inserts, updates or deletes a conversation, in ANY context (the watch
///    relay and Siri write through their own), counted by `generation`;
///  * the number of conversations the query returned, and its first one, so an insert
///    seen by the query before its save still counts;
///  * the scope picker and the set of open folders;
///  * the calendar day, because "Today", "Yesterday" and the month folders are relative
///    to it.
/// Anything else, a push, a pop, a badge, the selection, is answered from the cache.
///
/// A reference type held in `@State` and deliberately NOT observable: reading or filling
/// it must never itself invalidate a body.
@MainActor
final class ThreadListLayoutCache {

    private struct Key: Equatable {
        let generation: Int
        let count: Int
        let first: PersistentIdentifier?
        let scope: String
        let expanded: Set<ThreadSection>
        let day: Date
    }

    private var key: Key?
    private var cached: ThreadListLayout?
    private var headers: [ThreadSection: (key: HeaderKey, header: FolderHeaderModel)] = [:]

    /// Everything a folder's header is made of: whether it is open, how many conversations
    /// it holds, and its newest and oldest dates (members are sorted newest first). Kept
    /// across layout rebuilds, so a new conversation landing in Today recomputes Today's
    /// layout but not every month folder's summary.
    private struct HeaderKey: Equatable {
        let expanded: Bool
        let count: Int
        let newest: Date?
        let oldest: Date?
    }

    func layout(for threads: [JesseThread], scope: String, expanded: Set<ThreadSection>,
                build: () -> ThreadListLayout) -> ThreadListLayout {
        Self.watchSaves()
        let now = Key(generation: Self.generation, count: threads.count,
                      first: threads.first?.persistentModelID, scope: scope,
                      expanded: expanded, day: Calendar.current.startOfDay(for: .now))
        if now == key, let cached { return cached }
        let built = build()
        key = now
        cached = built
        return built
    }

    /// A folder's header, recomputed only when what it is made of changed (`HeaderKey`).
    func header(for rendered: RenderedThreadSection,
                build: () -> FolderHeaderModel) -> FolderHeaderModel {
        let key = HeaderKey(expanded: rendered.isExpanded, count: rendered.threads.count,
                            newest: rendered.threads.first?.updatedAt,
                            oldest: rendered.threads.last?.updatedAt)
        if let held = headers[rendered.section], held.key == key { return held.header }
        let built = build()
        headers[rendered.section] = (key, built)
        return built
    }

    /// Bumped by every save that touches a conversation, in any context.
    private(set) static var generation = 0
    private static var observer: (any NSObjectProtocol)?

    private static func watchSaves() {
        guard observer == nil else { return }
        // `queue: nil`, so a save on the main actor bumps the generation before `save()`
        // returns, ahead of the body its query refetch schedules. A save in a background
        // context hops over.
        observer = NotificationCenter.default.addObserver(
            forName: ModelContext.didSave, object: nil, queue: nil) { note in
            let keys: [ModelContext.NotificationKey] = [.insertedIdentifiers, .updatedIdentifiers,
                                                        .deletedIdentifiers]
            let touched = keys.contains { key in
                (note.userInfo?[key.rawValue] as? [PersistentIdentifier] ?? [])
                    .contains { $0.entityName == "JesseThread" }
            }
            guard touched else { return }
            if Thread.isMainThread {
                MainActor.assumeIsolated { generation += 1 }
            } else {
                Task { @MainActor in generation += 1 }
            }
        }
    }
}

/// The abandoned conversations `pruneEmpty` removes: purely local (no `sessionId`, and never
/// registered with the bridge) and with no turns, unless the caller says to keep one. A chat the
/// list adopted before its first turn finished has no session yet, but it is registered: only
/// the bridge may take it away.
///
/// EMPTINESS IS ANSWERED BY THE STORE, never by touching a conversation's turns. This
/// used to loop over every conversation in the list and read `turns.isEmpty` first, which
/// faulted every conversation's turns into the main context on every return to Chats and
/// every composer departure: 48 ms per tab cycle at 1,000 conversations, and the turns'
/// full text left resident. The predicate below is evaluated in SQL (and against pending
/// in-memory inserts, so a `+` not yet saved is still found), so only the handful of
/// candidates are ever materialized, and a turn object never is.
enum EmptyConversations {

    static func candidates() -> FetchDescriptor<JesseThread> {
        FetchDescriptor<JesseThread>(
            predicate: #Predicate { $0.sessionId == nil && $0.registeredAt == nil && $0.turns.isEmpty })
    }

    /// Test hook: how many conversations the last reap loaded. Only candidates may be, so a
    /// conversation with turns is never even materialized, let alone its turns faulted.
    private(set) static var lastLoaded = 0

    /// Delete every candidate `keep` does not claim, with its stored draft, and save.
    /// Returns how many went.
    @discardableResult
    static func reap(in context: ModelContext, keeping keep: (UUID) -> Bool) -> Int {
        let found = (try? context.fetch(candidates())) ?? []
        lastLoaded = found.count
        var reaped = 0
        for thread in found where !keep(thread.id) {
            ComposerDraftStore.shared.delete(thread.id)
            context.delete(thread)
            reaped += 1
        }
        if reaped > 0 {
            do {
                try context.save()
            } catch {
                Log.run.error("pruneEmpty save failed: \(error.localizedDescription)")
            }
        }
        return reaped
    }
}

/// A list row. Idle, it's one primary line (the resolved title) and the relative
/// last-activity time — nothing else (PR #22). While a search is active
/// (`searchHit` set) the second line becomes a matched-text SNIPPET with
/// the matched range(s) highlighted, so a hit — including one surfaced only by an
/// expansion term — explains itself; this is a deliberate search-only exception,
/// not a permanent preview line. The title is `displayTitle`: the cached AI title
/// when present (even mid-refresh — the last good title, never blank), else the
/// derived first-words title. A live spinner shows while the turn runs.
struct ThreadRow: View {
    let thread: JesseThread
    let running: Bool
    /// Whether this thread has any undelivered (`.failed`) outbox message — shows a
    /// small orange badge so the list surfaces "something didn't send" at a glance.
    var hasFailedOutbox: Bool = false
    /// This row's search hit while searching, nil when idle. Set switches the second
    /// line to the snippet.
    var searchHit: ThreadSearchHit?
    /// The query entries this row's snippet highlights (`ThreadSearchResult.queries(for:)`).
    var searchQueries: [String] = []

    /// Cut lazily, only for rows on screen, from the one source text the search pass
    /// recorded: never a rescan or a re-sort of the thread's turns.
    private var snippet: SearchSnippet? {
        searchHit.flatMap { searchSnippet(for: $0, queries: searchQueries) }
    }

    /// The width the unread dot's slot always occupies, whether or not a dot is in it.
    /// A fixed slot rather than a conditional view, so titles line up down the list
    /// instead of shifting sideways as threads are read.
    static let unreadSlotWidth: CGFloat = 12
    /// The dot's diameter. Small enough to read as punctuation next to the title rather
    /// than as a control.
    static let unreadDotSize: CGFloat = 8

    var body: some View {
        HStack(spacing: 10) {
            // NEVER COLOUR ALONE. The dot says "unread" in the accent colour, and the
            // title goes semibold to say the same thing again in weight — so the row is
            // still legible to someone who cannot separate the accent from the background,
            // and the accessibility label below says it a third time in words.
            ZStack {
                if thread.hasUnreadReply {
                    Circle()
                        .fill(Color.accentColor)
                        .frame(width: Self.unreadDotSize, height: Self.unreadDotSize)
                }
            }
            .frame(width: Self.unreadSlotWidth)
            // Said a third time, in words. It is the row's LEADING element, so VoiceOver
            // announces "Unread reply" before the title and the timestamp and a swipe
            // through the list surfaces the unread ones without waiting each row out.
            // Labelling this slot rather than combining the whole row keeps the star, the
            // relative date and the undelivered badge as their own announcements.
            .accessibilityHidden(!thread.hasUnreadReply)
            .accessibilityLabel("Unread reply")
            VStack(alignment: .leading, spacing: 3) {
                HStack(spacing: 5) {
                    if thread.isFavorite {
                        Image(systemName: "star.fill")
                            .font(.caption2)
                            .foregroundStyle(.yellow)
                            .accessibilityLabel("Favorite")
                    }
                    Text(displayTitle(for: thread))
                        .fontWeight(thread.hasUnreadReply ? .semibold : .regular)
                        .lineLimit(1)
                }
                if let snippet {
                    // Search-only: the matched excerpt, matched terms emphasized.
                    Text(highlighted(snippet))
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .lineLimit(2)
                } else {
                    Text(thread.updatedAt, format: .relative(presentation: .named))
                        .font(.caption)
                        .foregroundStyle(.secondary)
                }
            }
            Spacer()
            if hasFailedOutbox {
                Image(systemName: "exclamationmark.circle.fill")
                    .font(.caption)
                    .foregroundStyle(.orange)
                    .accessibilityLabel("Undelivered message")
            }
            if running {
                ProgressView()
                    .controlSize(.small)
            }
        }
        .padding(.vertical, 2)
    }

    /// Build an `AttributedString` from a snippet, emphasizing the matched range(s)
    /// (bold + accent tint) so the term that caused the match stands out.
    private func highlighted(_ snippet: SearchSnippet) -> AttributedString {
        var attributed = AttributedString(snippet.text)
        for range in snippet.ranges {
            guard let lo = AttributedString.Index(range.lowerBound, within: attributed),
                  let hi = AttributedString.Index(range.upperBound, within: attributed) else {
                continue
            }
            attributed[lo..<hi].font = .caption.bold()
            attributed[lo..<hi].foregroundColor = .accentColor
        }
        return attributed
    }
}
