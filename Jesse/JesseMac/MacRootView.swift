import SwiftUI
import JesseOps
import SwiftData
import JesseCore
import JesseNetworking
import JesseConversations
import JesseSearch
import JesseTodayDisplay
import JesseVault

// The Mac shell: a NavigationSplitView with the thread list on the left and the
// selected conversation on the right — the big-screen affordance the plan calls for
// (list + detail, full keyboard, wide layout). The list renders from the local store
// (cache-first: instant paint, works offline) and reconciles from `GET /jesse/sessions`
// in the background; phone-started threads appear via that server list.
//
// The sidebar is driven by the shared `threadListLayout` (via `MacThreadListModel`),
// not a bare @Query sort, so grouping / favorites / origin are computed by exactly
// the same code the iPhone uses. A scope control (all vs favorites) flips between the
// full date-sectioned layout and the flat favorites list, and each row can be starred.

// The window's top-level shell: a three-tab split between the existing Chats
// experience (the NavigationSplitView, with all its selection / ⌘N / ⌘R / ⌘, /
// favorites / archive / search behavior unchanged), the vault's day file
// (`MacTodayView`) and the bridge-fed Health tab. Only this tab chrome is
// Mac-specific; each tab's content is otherwise exactly what it was.
//
// CHATS LEADS, TODAY IS SECOND, matching the iPhone's tab bar exactly
// (`RootTabView.Tab.allCases`). The order is one decision for both platforms and is
// asserted on the iPhone side, where the tabs are an enum a test can read; this
// window is a hand-written list and must be kept in step with it by hand. The
// glyphs are the iPhone's too — `sunrise` for Today, which is where the day gets
// started. Each tab owns its own ⌘R, which is unambiguous because only the selected
// tab's toolbar is live — the Health tab has worked that way since it landed.
struct MacShellView: View {
    /// The four tabs, named so one of them can be SELECTED from code. A hand-written enum
    /// rather than the iPhone's `RootTabView.Tab`, which lives in a target this one cannot
    /// import; the comment above already says the two lists are kept in step by hand.
    ///
    /// It exists because a strand's menu can say `Search this strand` from the Today tab,
    /// and answering that means putting the Vault tab on screen. A `TabView` with no
    /// selection cannot be driven at all.
    enum Tab: Hashable {
        case chats, today, health, vault
    }

    @Environment(MacCoordinator.self) private var coordinator
    @Environment(\.scenePhase) private var scenePhase
    /// Store-open failure banner, threaded down to the Chats tab.
    var storeError: Error?

    /// The tab on screen. Chats leads, as on the iPhone.
    @State private var tab: Tab = .chats

    /// The Vault tab's model, and with it this Mac's index. Built HERE rather than in the
    /// tab because the indexer is driven by the WINDOW becoming active, which is a fact
    /// about the app and not about which tab is showing. The real on-device expander is
    /// injected at this one point, exactly as the sidebar's search does below.
    @State private var vaultModel: VaultBrowserModel

    /// The conversation search's expander, for a test; nil is the real on-device one.
    private let searchExpander: (any QueryExpanding)?

    /// This window's menu-command state, published to the menu bar as a focused scene value
    /// (`MacConversationCommands`).
    @State private var commands: MacWindowCommands

    /// `vaultModel`, `initialTab` and `commands` are for a test that hosts the whole shell
    /// over a scratch vault (so it never reads the folder this Mac holds) and drives its
    /// commands. The app passes none of them.
    init(storeError: Error? = nil, vaultModel: VaultBrowserModel? = nil,
         initialTab: Tab = .chats, commands: MacWindowCommands? = nil,
         searchExpander: (any QueryExpanding)? = nil) {
        self.storeError = storeError
        self.searchExpander = searchExpander
        _tab = State(initialValue: initialTab)
        _commands = State(initialValue: commands ?? MacWindowCommands())
        _vaultModel = State(initialValue: vaultModel ?? VaultBrowserModel(
            expander: VaultModelExpansion(FoundationModelExpander())))
    }

    var body: some View {
        TabView(selection: $tab) {
            MacRootView(storeError: storeError, commands: commands, isActive: tab == .chats,
                        searchExpander: searchExpander)
                .safeAreaInset(edge: .top, spacing: 0) {
                    AwayProfileBanner(configuration: coordinator.configStore.opsConfiguration)
                }
                .tabItem { Label("Chats", systemImage: "bubble.left.and.bubble.right") }
                .tag(Tab.chats)
            MacTodayView(configStore: coordinator.configStore, onOpenVaultNote: openVaultNote)
                // The profile the day is derived in, above the day itself — the same shared
                // banner the phone shows, from the same model.
                .safeAreaInset(edge: .top, spacing: 0) {
                    AwayProfileBanner(configuration: coordinator.configStore.opsConfiguration,
                                      alwaysShowName: true)
                }
                .tabItem { Label("Today", systemImage: "sunrise") }
                .tag(Tab.today)
            MacHealthView(configStore: coordinator.configStore)
                .tabItem { Label("Health", systemImage: "heart.text.square") }
                .tag(Tab.health)
            // FOURTH, and last, mirroring the iPhone's bar (`RootTabView.Tab.allCases`):
            // every note on this Mac, searchable with the Studio asleep.
            // Hosted rather than rendered bare: the host is where a strand discussion
            // started from a `Strands/` row is staged and presented, which is a
            // conversation and so does not belong on this shell. See `MacVaultTabView`.
            MacVaultTabView(model: vaultModel)
                .tabItem { Label("Vault", systemImage: "text.book.closed") }
                .tag(Tab.vault)
        }
        // `Search this strand`, for both tabs that list a strand: only this shell can put
        // the Vault tab on screen, and doing so touches no conversation.
        //
        // ITS SIBLING DOES NOT LIVE HERE. `Discuss this strand` opens a conversation, and
        // the thread it needs while its sheet is up is held by the tab that started it —
        // `MacTodayView` and `MacVaultTabView` — which is where the phone holds its own,
        // and which keeps a save to one thread from re-evaluating a body that builds all
        // four tabs.
        .environment(\.strandRecord, StrandRecordAction { slug, section in
            showStrandRecord(slug, section: section)
        })
        // The conversation list's poll, once per window and HERE rather than on the Chats tab:
        // a conversation started on the phone should be in the sidebar when Jeremy switches
        // back to Chats, whichever tab he was reading. See `MacSessionPoller`.
        .macSessionPolling()
        // The menu bar reads this window's commands while the window is key.
        .focusedSceneValue(\.macWindowCommands, commands)
        .onChange(of: tab, initial: true) { _, now in commands.tab = now }
        // All reminders hangs on the Today tab: a tapped reminder notification (RM4) puts
        // that tab up first.
        .onChange(of: MacNotificationDelegate.reminders.presentsList) { _, presented in
            if presented { tab = .today }
        }
        // Command F: the Vault tab searches its notes; every other tab searches
        // conversations, which means putting the Chats tab on screen first.
        .onChange(of: commands.searchRequest) { _, request in
            guard request != nil else { return }
            commands.searchRequest = nil
            if tab == .vault {
                vaultModel.searchFocusRequested = true
            } else {
                tab = .chats
                commands.chatsSearchFocusPending = true
            }
        }
        // The vault index's one automatic trigger, the same one the iPhone uses: the window
        // becoming active is when the synced folder may have changed behind the app's back.
        // Debounced to once per 30 seconds inside the indexer, and never on a timer.
        .onChange(of: scenePhase, initial: true) { _, phase in
            guard phase == .active else { return }
            // The reminders, which may have fired or been answered elsewhere meanwhile.
            Task { await MacNotificationDelegate.reminders.load() }
            vaultModel.refresh()
            vaultModel.indexer.reindexIfDue()
            // AND the captures, the same pass the phone runs on activation: re-read only the
            // files the write log names, change a status, never re-append.
            Task { await InboxCaptureService.shared.verifyRecent() }
        }
    }

    /// **Show one strand's record in the Vault tab**, optionally at one section. The tab
    /// first, then the narrowing, so the screen that changes is the one on display.
    /// **Open one note in the Vault tab**: a Studio run's Inbox report.
    private func openVaultNote(_ path: String) {
        tab = .vault
        vaultModel.openNote(path)
    }

    private func showStrandRecord(_ slug: String, section: VaultStrandSection) {
        tab = .vault
        vaultModel.showStrand(slug, section: section)
    }
}

struct MacRootView: View {
    @Environment(\.modelContext) private var context
    @Environment(MacCoordinator.self) private var coordinator

    /// The window's menu-command state: this view publishes what the Conversations menu may
    /// offer and carries out what it asks for.
    let commands: MacWindowCommands
    /// Whether the Chats tab is the one on screen. Only then does the menu act on it.
    let isActive: Bool

    /// The raw store rows. Sort order here is immaterial; `threadListLayout` groups
    /// and orders them, and the @Query just keeps the set live as the store changes.
    @Query(sort: \JesseThread.updatedAt, order: .reverse) private var threads: [JesseThread]

    /// Opens the macOS Settings scene (see `JesseMacApp`). Used for every in-window route
    /// to Settings so there is a single settings surface, reachable even when the sidebar
    /// toolbar is not (an unconfigured window, or the Health tab).
    @Environment(\.openSettings) private var openSettings

    @State private var selection: UUID?
    @State private var confirmMorningRoutine = false
    // The last local day (`yyyy-MM-dd`) this device fired the morning routine. Same key
    // as the phone's, so the two spell "today" the same way; it changes the
    // confirmation's wording only, never whether either action is offered.
    @AppStorage(MorningRoutine.lastFiredDayKey) private var morningRoutineLastFiredDay = ""
    /// Scope (all / favorites / archived) + folder-expansion state + the two-tier
    /// search, wrapping the shared layout. The production on-device expander is
    /// injected HERE, in the view, on purpose: the view model defaults to the inert
    /// `NoExpansion` so unit tests never spin up the real on-device model. Do not
    /// push `FoundationModelExpander()` down into a test-reachable default. The
    /// Settings toggle drives the tier's enabled flag each keystroke.
    @State private var listModel: MacThreadListModel

    // Whether the on-device query-expansion tier is enabled (Settings toggle, default
    // ON). Off -> no `expand` calls, pure Tier-1 multi-token search. Same key and
    // default as the iPhone's Settings toggle.
    @AppStorage("searchExpansionEnabled") private var searchExpansionEnabled = true
    // Prewarm the model once per search session (on the first keystroke), reset when
    // the query clears. `.searchable` focus isn't directly observable, and prewarm is
    // an idempotent no-op when the model is unavailable.
    @State private var didPrewarm = false

    /// Store-open failure banner (in-memory fallback — history not being saved).
    var storeError: Error?

    /// Whether the caret is in the sidebar's search field. Command F sets it.
    @State private var searchFocused = false

    /// `searchExpander` is for a test, which passes an inert one; the app passes nothing and
    /// gets the real on-device expander (see `listModel`).
    init(storeError: Error? = nil, commands: MacWindowCommands = MacWindowCommands(),
         isActive: Bool = true, searchExpander: (any QueryExpanding)? = nil) {
        self.storeError = storeError
        _listModel = State(initialValue: MacThreadListModel(
            searchExpander: searchExpander ?? FoundationModelExpander()))
        self.commands = commands
        self.isActive = isActive
    }

    private var selectedThread: JesseThread? {
        threads.first { $0.id == selection }
    }

    /// The sidebar shape, computed by the shared pure function so the Mac matches iOS.
    /// While a search shows it is the settled ranked result, which the shared model
    /// republishes when expansion terms arrive, so the list widens by itself.
    private var layout: ThreadListLayout {
        listModel.layout(threads, now: .now, calendar: .current)
    }

    /// Whether a search is active (the typed query is non-blank).
    private var isSearching: Bool {
        !listModel.searchText.trimmingCharacters(in: .whitespacesAndNewlines).isEmpty
    }

    /// Whether the resolved layout has no rows at all (used only to show the search
    /// no-results state; grouping never yields empty sections).
    private var layoutIsEmpty: Bool {
        switch layout {
        case .flat(let t): return t.isEmpty
        case .sectioned(let s): return s.allSatisfy { $0.threads.isEmpty }
        }
    }

    /// Give the search model its index and build it in the background, once the field
    /// gains focus (or the first keystroke lands), and warm the on-device model.
    private func prepareSearch() {
        listModel.search.attach(context.container)
        listModel.search.prepare(threads)
        if searchExpansionEnabled && !didPrewarm {
            listModel.search.prewarm()
            didPrewarm = true
        }
    }

    /// Feed the live query into the shared search model. Cheap on every keystroke: the
    /// model debounces, runs the pass off the main actor, and gates, caches and cancels
    /// the expansion tier. With the tier off in Settings the pass still runs on the
    /// typed query alone and the expander is never called.
    private func driveSearch() {
        if listModel.searchText.isEmpty {
            didPrewarm = false
        } else {
            prepareSearch()
        }
        listModel.updateSearch(threads, enabled: searchExpansionEnabled)
    }

    var body: some View {
        NavigationSplitView {
            sidebar
                .navigationSplitViewColumnWidth(min: 240, ideal: 300, max: 420)
        } detail: {
            Group {
                if let thread = selectedThread {
                    MacThreadDetailView(thread: thread)
                        .id(thread.id)
                } else {
                    MacEmptyDetail(configured: coordinator.configStore.isConfigured) {
                        openSettings()
                    }
                }
            }
        }
        .safeAreaInset(edge: .top) {
            if storeError != nil { MacStoreErrorBanner() }
        }
        .task {
            // Prune abandoned ⌘N threads BEFORE syncing, so an empty stub never reaches the
            // merge or the list. `newChat` inserts AND SAVES immediately (the Mac has no
            // deferred-insert path), so an unused new chat is a persisted empty row, and they
            // accumulate and read exactly like duplicates. The phone already prunes on its
            // list appear; this is the Mac's half.
            pruneEmptyThreads()
            // Debounced like every automatic trigger, so the Chats tab coming back on screen
            // right after a poll tick or an activation pull does not pay for a second one.
            await coordinator.refreshSessionsUnlessRecent(context: context)
        }
        // The sidebar's half of the wake story. A Mac that slept holds a dead socket and
        // a `lastError` from the first request that noticed; without a re-pull on wake
        // the list stays stale and the window stays red until someone hits the refresh
        // button. See `MacWake`.
        //
        // Debounced: a return to `.active` arrives together with the app's
        // `didBecomeActiveNotification`, which `macSessionPolling` also pulls on.
        .onReconnect {
            Task { await coordinator.refreshSessionsUnlessRecent(context: context) }
        }
        // AND WHAT THIS MAC ANSWERED WHILE IT WAS AWAY. An exchange the on-device model
        // handled with the Studio asleep is persisted, not sent, because there was nowhere to
        // send it; the bridge coming back is the moment it goes, with no message from Jeremy
        // needed. `initial: true` so a launch that finds the bridge already there drains too.
        .onChange(of: BridgeReachabilityModel.shared.state, initial: true) { _, state in
            guard state == .reachable else { return }
            coordinator.sendPendingOfflineReviews(context: context)
        }
        // THE DOCK TILE FOLLOWS THE LIST, the Mac's half of the phone's icon badge, from
        // the same count. `nil` at zero, because `"0"` on a Dock tile is a badge saying
        // there is nothing to see.
        .onChange(of: unreadCount, initial: true) { _, count in
            NSApp.dockTile.badgeLabel = count > 0 ? String(count) : nil
        }
    }

    /// Conversations holding a reply nobody has seen — the Dock tile's number, from the
    /// same counter the phone's tab badge and icon read.
    ///
    /// It used to be `jesseUnreadCount(threads)` over the sidebar's own query. That was
    /// cheaper here than it was on the phone (this view IS the list, so it is entitled to
    /// re-render when a conversation changes — see `sidebar`), which is exactly why the
    /// `@Query` above stays: the sidebar renders from it, the selection resolves through
    /// it, and the empty-thread reaper walks it. What moved is only WHERE THE NUMBER COMES
    /// FROM, so that the rule, the coalescing and the change-detection have one
    /// implementation for both shells rather than a count per window.
    private var unreadCount: Int { unread.unreadCount }

    /// The one counter for this store, resolved from the container the same way the
    /// phone's shell resolves it.
    private var unread: UnreadCounter { UnreadCounter.shared(for: context.container) }

    /// Delete never-used empty threads: no turns, never sent (no session), no unsent draft,
    /// and not the one currently running. Deliberately narrow, so it can never take a thread
    /// whose turn is in flight or one that holds any history.
    ///
    /// The draft clause is the phone's too: a turn-less conversation holding a typed message
    /// is a message in progress, and reaping it here would destroy both the draft and the
    /// conversation it belongs to. A deliberately emptied draft does not count.
    private func pruneEmptyThreads() {
        var pruned = 0
        for t in threads where t.turns.isEmpty
            && (t.sessionId ?? "").isEmpty
            && t.registeredAt == nil
            && ComposerDraftStore.shared.mayReap(t.id)
            && !coordinator.isRunning(t.id) {
            if selection == t.id { selection = nil }
            if let cid = t.conversationId, !cid.isEmpty { MacCursorStore.clear(cid) }
            ComposerDraftStore.shared.delete(t.id)
            context.delete(t)
            pruned += 1
        }
        if pruned > 0 { try? context.save() }
    }

    private var sidebar: some View {
        List(selection: $selection) {
            if let found = listModel.searchRows(threads) {
                // A search: one flat list in rank order, snippets on visible rows.
                let result = listModel.search.result
                ForEach(found, id: \.thread.id) {
                    row($0.thread, hit: $0.hit, queries: result.queries(for: $0.hit))
                }
            } else {
                switch layout {
                case .flat(let threads):
                    // Favorites scope: one flat, newest-first list, no folder chrome.
                    ForEach(threads) { row($0) }
                case .sectioned(let sections):
                    ForEach(sections) { rendered in
                        if rendered.isFolder {
                            folderSection(rendered)
                        } else {
                            // Loose day rows: today / yesterday / the one weekday.
                            Section(rendered.section.title()) {
                                ForEach(rendered.threads) { row($0) }
                            }
                        }
                    }
                }
            }
        }
        .safeAreaInset(edge: .top) {
            VStack(spacing: 0) {
                // THE SEARCH FIELD LIVES IN THE COLUMN, not the toolbar: see
                // `MacSidebarSearchField` for why a `.searchable` cannot be used here.
                MacSidebarSearchField(text: $listModel.searchText, isFocused: $searchFocused,
                                      prompt: SearchFieldDriving.prompt)
                    .padding(.horizontal, 10)
                    .padding(.top, 6)
                scopePicker
                // What the on-device tier is doing: expanding, or the terms it added.
                SearchExpansionCaption(model: listModel.search, searchActive: isSearching)
                    .padding(.horizontal, 12)
                    .padding(.bottom, isSearching ? 4 : 0)
            }
        }
        .overlay { emptyState }
        // Live sidebar search, matching the iPhone: a debounced pass off the main actor,
        // widened by on-device query expansion when available. On the first
        // keystroke the model is prewarmed; every keystroke re-drives it.
        .modifier(SearchFieldDriving(
            text: $listModel.searchText, presentsField: false, focus: $searchFocused,
            threadCount: threads.count, newestStamp: threads.first?.updatedAt,
            expansionEnabled: searchExpansionEnabled,
            onFocus: prepareSearch,
            onQuery: { _ in driveSearch() },
            onThreadsChanged: { listModel.search.threadsChanged(threads) }))
        .navigationTitle("Jesse")
        // DECLARATION ORDER IS LEFT-TO-RIGHT, ordered by taps per day exactly as on the
        // iPhone: New Chat is the most-used action here so it is declared LAST and sits
        // farthest right, the morning routine is next, then Refresh. See README, "UI
        // conventions".
        //
        // THREE ITEMS, AND NO SIDEBAR TOGGLE, BECAUSE THIS SECTION IS THE SIDEBAR'S WIDTH.
        // It renders above the sidebar, beside the window buttons, and at the narrowest
        // width the split view allows it holds exactly three buttons; a fourth item goes into
        // the toolbar's overflow menu, clipped from the trailing end, which is where New Chat
        // sits. The system's sidebar toggle is that fourth item, so it is removed here; hiding
        // the sidebar stays in the menu bar, with its shortcut. Settings (app menu, ⌘,), the
        // favorites filter (the picker below, Conversations menu, ⇧⌘F) and Archive (each
        // row's context menu and swipe, Conversations menu, ⇧⌘A) are reached elsewhere.
        // `MacSearchVisibilityTests` pins that every item here is laid out at that width.
        .toolbar(removing: .sidebarToggle)
        .toolbar {
            ToolbarItemGroup {
                Button { Task { await coordinator.refreshSessions(context: context) } } label: {
                    Label("Refresh", systemImage: "arrow.clockwise")
                }
                .keyboardShortcut("r", modifiers: .command)
                // The morning routine, as a button — the Mac half of the phone's Chats
                // toolbar item, sending the same bytes from the same shared constant.
                // `cup.and.saucer` because both sun glyphs are spoken for: `sun.horizon`
                // is the Health tab's "Start new day" and `sunrise` is the Today tab.
                //
                // NO KEYBOARD SHORTCUT, unlike the other buttons in this group. They are
                // cheap and reversible (a new chat, a refresh); this one starts a routine that runs for
                // minutes and rewrites the day file, and a shortcut is exactly how it
                // would get fired by a mistyped ⌘-something. Being heavy is also why it
                // sits inward of New Chat rather than in the rightmost, mis-click slot.
                Button { confirmMorningRoutine = true } label: {
                    Label(MorningRoutine.dialogTitle, systemImage: "cup.and.saucer")
                }
                .help("Run the full start of day routine")
                .disabled(!coordinator.configStore.isConfigured)
                Button { newChat() } label: { Label("New Chat", systemImage: "square.and.pencil") }
                    .keyboardShortcut("n", modifiers: .command)
                    .disabled(!coordinator.configStore.isConfigured)
            }
        }
        // Same confirmation as the phone, from the same shared copy: a click starts a
        // routine that runs for minutes. Start-of-day alone leads and reads as the
        // default; the health and diet refresh is the explicit second choice.
        .confirmationDialog(MorningRoutine.dialogTitle, isPresented: $confirmMorningRoutine) {
            Button(MorningRoutine.startAction) { startMorningRoutine(includeHealth: false) }
            Button(MorningRoutine.includeHealthAction) { startMorningRoutine(includeHealth: true) }
            Button("Cancel", role: .cancel) {}
        } message: {
            Text(MorningRoutine.confirmationMessage(lastFiredDay: morningRoutineLastFiredDay.isEmpty
                                                        ? nil : morningRoutineLastFiredDay,
                                                    now: .now))
        }
        // The Conversations menu: what it may offer, and what it asks for.
        .onChange(of: menuState, initial: true) { _, state in commands.conversations = state }
        .onDisappear { commands.conversations = nil }
        .onChange(of: commands.pending) { _, filed in
            guard let filed, isActive else { return }
            commands.pending = nil
            perform(filed.request)
        }
        // Command F, once the shell has put this tab on screen. `initial` because the tab
        // may have been built by that very switch.
        .onChange(of: commands.chatsSearchFocusPending, initial: true) { _, pending in
            guard pending else { return }
            commands.chatsSearchFocusPending = false
            searchFocused = true
        }
    }

    /// What the Conversations menu may offer while this tab is on screen.
    private var menuState: MacWindowCommands.Conversations? {
        guard isActive else { return nil }
        return MacWindowCommands.Conversations(
            favoritesShown: listModel.scope == .favorites,
            selectionArchived: selectedThread?.isArchived,
            canStartChat: coordinator.configStore.isConfigured)
    }

    /// A Conversations menu item, carried out by the same code as the control it mirrors.
    private func perform(_ request: MacWindowCommands.Request) {
        switch request {
        case .toggleFavorites: listModel.toggleFavoritesScope()
        case .archiveSelected: archiveSelected()
        case .newChat:
            if coordinator.configStore.isConfigured { newChat() }
        case .refresh:
            Task { await coordinator.refreshSessions(context: context) }
        }
    }

    /// Fire the morning routine and SELECT the conversation, so the briefing streams
    /// into the detail column while it runs. `MacHealthView.startNewDay()` deliberately
    /// does not select — its output is a dashboard on another tab — but this turn's
    /// output IS the conversation, and it is the thing Jeremy is waiting to read.
    private func startMorningRoutine(includeHealth: Bool) {
        // `newChat()`'s insert-and-save, plus the Health tab's detached send. Selecting
        // after the save keeps the sidebar row and the detail column agreeing on one
        // identity. `pruneEmptyThreads` cannot take this thread: it runs once from the
        // shell's `.task`, and it already excludes the thread whose turn is in flight.
        let thread = JesseThread(mode: .tell)
        context.insert(thread)
        try? context.save()
        selection = thread.id
        let text = MorningRoutine.prompt(now: .now, includeHealthNewDay: includeHealth)
        Task {
            await coordinator.send(text: text, mode: .tell, thread: thread, context: context,
                                   sentFor: PromptSender.morningRoutine)
        }
        morningRoutineLastFiredDay = MorningRoutine.dayStamp(.now)
    }

    /// The scope control: a segmented picker matching the iPhone's tabs. All and
    /// Favorites exclude archived threads; Archived shows only hidden conversations.
    private var scopePicker: some View {
        Picker("Scope", selection: $listModel.scope) {
            Text("All").tag(MacThreadListModel.Scope.all)
            Text("Favorites").tag(MacThreadListModel.Scope.favorites)
            Text("Archived").tag(MacThreadListModel.Scope.archived)
        }
        .pickerStyle(.segmented)
        .labelsHidden()
        .padding(.horizontal, 10)
        .padding(.vertical, 6)
    }

    /// Empty-state overlays: nothing at all, or the favorites scope with no stars yet.
    @ViewBuilder
    private var emptyState: some View {
        if threads.isEmpty {
            ContentUnavailableView(
                "No conversations yet",
                systemImage: "bubble.left.and.bubble.right",
                description: Text(coordinator.configStore.isConfigured
                    ? "Start one with the compose button, or pull your phone’s conversations with Refresh."
                    : "Pair with Jesse in Settings to begin."))
        } else if isSearching && layoutIsEmpty {
            // A search is active but nothing in this scope matches, neither the typed
            // query nor any expansion term. Clearing the field restores the list.
            ContentUnavailableView.search(text: listModel.searchText)
        } else if listModel.scope == .favorites, case .flat(let list) = layout, list.isEmpty {
            ContentUnavailableView(
                "No favorites yet",
                systemImage: "star",
                description: Text("Star a conversation to keep it here."))
        } else if listModel.scope == .archived, case .flat(let list) = layout, list.isEmpty {
            ContentUnavailableView(
                "No archived conversations",
                systemImage: "archivebox",
                description: Text("Archive a conversation to hide it from your list. It stays here until you restore it."))
        }
    }

    /// One sidebar row, with a star affordance plus context-menu and swipe toggles,
    /// mirroring the iPhone. Selection stays tagged by thread id so restoring the
    /// selected conversation across relaunches keeps working.
    private func row(_ thread: JesseThread, hit: ThreadSearchHit? = nil,
                     queries: [String] = []) -> some View {
        MacThreadRow(thread: thread,
                     running: coordinator.isRunning(thread.id),
                     searchHit: hit,
                     searchQueries: queries,
                     onToggleFavorite: { toggleFavorite(thread) })
            .tag(thread.id)
            .contextMenu {
                Button { toggleFavorite(thread) } label: {
                    Label(thread.isFavorite ? "Unfavorite" : "Favorite",
                          systemImage: thread.isFavorite ? "star.slash" : "star")
                }
                Button { toggleArchived(thread) } label: {
                    Label(thread.isArchived ? "Unarchive" : "Archive",
                          systemImage: thread.isArchived ? "tray.and.arrow.up" : "archivebox")
                }
                // IN THIS MENU, not a second `.contextMenu` on the row: two context menus
                // on one List row produce an arbitrary winner, and the loser's items
                // silently vanish.
                Button { toggleRead(thread) } label: {
                    Label(thread.hasUnreadReply ? "Mark as Read" : "Mark as Unread",
                          systemImage: thread.hasUnreadReply ? "envelope.open" : "envelope.badge")
                }
                Divider()
                Button(role: .destructive) { delete(thread) } label: {
                    Label("Delete", systemImage: "trash")
                }
            }
            .swipeActions(edge: .leading) {
                Button { toggleFavorite(thread) } label: {
                    Label(thread.isFavorite ? "Unfavorite" : "Favorite",
                          systemImage: thread.isFavorite ? "star.slash" : "star")
                }
                .tint(.yellow)
            }
            // Archive / restore via a trailing swipe (distinct from the leading
            // favorite swipe and from Delete in the context menu). Hides the thread
            // from All / Favorites, or restores it from Archived. Local only.
            .swipeActions(edge: .trailing) {
                Button { toggleArchived(thread) } label: {
                    Label(thread.isArchived ? "Unarchive" : "Archive",
                          systemImage: thread.isArchived ? "tray.and.arrow.up" : "archivebox")
                }
                .tint(.indigo)
            }
    }

    /// A month bucket as a collapsible folder, mirroring the iPhone: a DisclosureGroup
    /// whose chevron reflects/toggles the shared `expandedFolders` state (collapsed by
    /// default hides the rows), with the deterministic count · date-range summary.
    @ViewBuilder
    private func folderSection(_ rendered: RenderedThreadSection) -> some View {
        let header = folderHeader(for: rendered, calendar: .current, locale: .current)
        Section {
            DisclosureGroup(isExpanded: folderBinding(for: rendered)) {
                ForEach(rendered.threads) { row($0) }
            } label: {
                HStack(spacing: 8) {
                    Image(systemName: "folder")
                        .foregroundStyle(.tint)
                    VStack(alignment: .leading, spacing: 2) {
                        Text(header.title).font(.headline)
                        Text(header.summary).font(.caption).foregroundStyle(.secondary)
                    }
                }
                .padding(.vertical, 2)
                .accessibilityElement(children: .combine)
                .accessibilityLabel("\(header.title), \(header.summary)")
            }
        }
    }

    /// Binding the folder's DisclosureGroup reads/writes: the getter reflects the
    /// resolved layout, the setter routes the toggle through the pure helper so a tap
    /// does exactly what the JesseConversations tests pin.
    private func folderBinding(for rendered: RenderedThreadSection) -> Binding<Bool> {
        Binding(
            get: { rendered.isExpanded },
            set: { open in
                if open != rendered.isExpanded {
                    listModel.toggleFolder(rendered.section)
                }
            })
    }

    private func toggleFavorite(_ thread: JesseThread) {
        listModel.toggleFavorite(thread)
        try? context.save()
        // Best-effort mirror to the bridge so the phone converges; self-healing if it
        // fails (see MacCoordinator.pushFavoriteChange).
        coordinator.pushFavoriteChange(for: thread)
    }

    /// Archive / restore one conversation through the shared seam, then persist and
    /// best-effort mirror the change to the bridge so the phone converges. Nothing is
    /// deleted; the flip just hides or re-shows the row locally.
    private func toggleArchived(_ thread: JesseThread) {
        listModel.toggleArchived(thread)
        try? context.save()
        coordinator.pushArchivedChange(for: thread)
    }

    /// Flip this conversation's read state by hand — the Mac's half of the phone's
    /// context-menu item, with the same rule: an unread one is marked read, a read one is
    /// marked unread (`readThroughMs` back to 0). Local-first, then best-effort mirrored
    /// so the phone converges.
    private func toggleRead(_ thread: JesseThread) {
        let nowMs = JesseThread.unixMillis(.now)
        let changed = thread.hasUnreadReply ? thread.markRead(nowMs: nowMs)
                                            : thread.markUnread(nowMs: nowMs)
        guard changed else { return }
        try? context.save()
        coordinator.pushReadChange(for: thread)
    }

    /// The ⌘⇧A action: archive / restore whatever thread is selected in the sidebar.
    /// No-op with no selection (the menu item is disabled then).
    private func archiveSelected() {
        guard let thread = selectedThread else { return }
        toggleArchived(thread)
    }

    private func newChat() {
        let thread = JesseThread(mode: .ask)
        context.insert(thread)
        try? context.save()
        selection = thread.id
    }

    private func delete(_ thread: JesseThread) {
        if selection == thread.id { selection = nil }
        // Durably enqueue the CONVERSATION's remote deletion BEFORE the local delete reads
        // it: the local delete stays instant; reclaiming every remote transcript bound to the
        // conversation (and the cross-device tombstone that converges the delete to the phone)
        // is best-effort and retried on the next list pull if the Studio is asleep now.
        if let cid = thread.conversationId, !cid.isEmpty {
            coordinator.enqueueSessionDeletion(cid)
            MacCursorStore.clear(cid)
        }
        // The draft no longer cascades with the row (it lives outside the object graph),
        // so it is dropped explicitly here.
        ComposerDraftStore.shared.delete(thread.id)
        context.delete(thread)
        try? context.save()
    }
}

/// One sidebar row: the best title we have (server AI title > derived first-message),
/// with a subtitle preview, a running spinner, and a star affordance reflecting and
/// toggling its favorite state.
struct MacThreadRow: View {
    let thread: JesseThread
    let running: Bool
    /// This row's search hit while searching, nil when idle: set, the second line is the
    /// highlighted matched snippet instead of the latest answer.
    var searchHit: ThreadSearchHit? = nil
    /// The query entries this row's snippet highlights (`ThreadSearchResult.queries(for:)`).
    var searchQueries: [String] = []
    /// Star / unstar this conversation (the parent persists the context).
    let onToggleFavorite: () -> Void

    /// The fixed-width slot the unread dot lives in, occupied whether or not a dot is in
    /// it, so titles stay aligned as threads are read. Matches the phone's row.
    static let unreadSlotWidth: CGFloat = 12
    static let unreadDotSize: CGFloat = 8

    var body: some View {
        HStack(spacing: 6) {
            // NEVER COLOUR ALONE: the dot and the semibold title say the same thing twice,
            // and the slot below says it a third time in words. Same rule as the phone's row.
            ZStack {
                if thread.hasUnreadReply {
                    Circle()
                        .fill(Color.accentColor)
                        .frame(width: Self.unreadDotSize, height: Self.unreadDotSize)
                }
            }
            .frame(width: Self.unreadSlotWidth)
            .accessibilityHidden(!thread.hasUnreadReply)
            .accessibilityLabel("Unread reply")
            VStack(alignment: .leading, spacing: 2) {
                HStack(spacing: 6) {
                    Text(displayTitle(for: thread))
                        .font(.body)
                        .fontWeight(thread.hasUnreadReply ? .semibold : .regular)
                        .lineLimit(1)
                    if running {
                        ProgressView().controlSize(.small)
                    }
                    Spacer(minLength: 0)
                }
                // The latest ANSWER, never a prompt the owner did not type and never narration.
                if let hit = searchHit,
                   let snippet = searchSnippet(for: hit, queries: searchQueries) {
                    // Search only: the matched excerpt, cut from the one text the pass
                    // recorded, the matched terms emphasized.
                    Text(highlighted(snippet))
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .lineLimit(2)
                } else if let last = thread.lastAnswerText {
                    Text(last)
                        .font(.caption)
                        .foregroundStyle(.secondary)
                        .lineLimit(1)
                }
            }
            // Filled star when starred, outline otherwise; a click toggles it.
            Button(action: onToggleFavorite) {
                Image(systemName: thread.isFavorite ? "star.fill" : "star")
                    .foregroundStyle(thread.isFavorite ? .yellow : .secondary)
                    .imageScale(.small)
            }
            .buttonStyle(.plain)
            .help(thread.isFavorite ? "Unfavorite" : "Favorite")
            .accessibilityLabel(thread.isFavorite ? "Unfavorite" : "Favorite")
        }
        .padding(.vertical, 2)
    }
}

/// The right pane before a thread is chosen.
struct MacEmptyDetail: View {
    let configured: Bool
    let openSettings: () -> Void

    var body: some View {
        VStack(spacing: 16) {
            Image(systemName: "bubble.left.and.bubble.right")
                .font(.system(size: 44)).foregroundStyle(.secondary)
            Text("Jesse for Mac").font(.title2.weight(.semibold))
            if configured {
                Text("Pick a conversation, or start a new one with ⌘N.")
                    .foregroundStyle(.secondary)
            } else {
                Text("Pair with Jesse to begin.").foregroundStyle(.secondary)
                Button("Open Settings", action: openSettings)
                    .buttonStyle(.borderedProminent)
            }
        }
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

struct MacStoreErrorBanner: View {
    var body: some View {
        HStack(alignment: .top, spacing: 8) {
            Image(systemName: "exclamationmark.triangle.fill")
            VStack(alignment: .leading, spacing: 2) {
                Text("Couldn’t open your saved conversations").font(.footnote.weight(.semibold))
                Text("This session won’t be saved. Your on-disk data wasn’t changed — relaunch to retry.")
                    .font(.caption)
            }
            Spacer(minLength: 0)
        }
        .foregroundStyle(.white)
        .padding(.horizontal, 14).padding(.vertical, 10)
        .frame(maxWidth: .infinity, alignment: .leading)
        .background(.red)
    }
}

extension MacThreadRow {
    /// An `AttributedString` from a snippet, the matched range(s) emphasized (bold +
    /// accent tint) so the term that caused the match stands out. Same as the phone's row.
    fileprivate func highlighted(_ snippet: SearchSnippet) -> AttributedString {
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
