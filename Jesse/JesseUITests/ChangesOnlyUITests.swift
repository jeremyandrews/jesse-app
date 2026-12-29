import XCTest

/// What the app asks for once it is up to date, and how a long chat opens, over a slow link
/// against a stub bridge with invented chats.
///
/// With `TEST_RUNNER_SY3_SHOTS_DIR=<dir>` on the `xcodebuild test` command line the screens are
/// also written there as PNGs.
final class ChangesOnlyUITests: XCTestCase {

    private static let loading = "Loading older messages…"
    private static let failed = "Could not load older messages"
    /// The app's retries (2, 5 and 15 seconds), plus a slow simulator.
    private static let patience: TimeInterval = 90

    private var stub: SlowBridgeStub!
    private var app: XCUIApplication!

    override func setUpWithError() throws {
        try super.setUpWithError()
        continueAfterFailure = false
        stub = try SlowBridgeStub(count: 200)
        stub.isCurrent = true
        app = XCUIApplication()
        app.launchEnvironment["JESSE_UITEST_BRIDGE"] = "127.0.0.1,\(stub.port),stub-token"
        app.launchEnvironment["JESSE_UITEST_EMPTY_STORE"] = "1"
        app.launchEnvironment["JESSE_MUTE"] = "1"
    }

    override func tearDownWithError() throws {
        app?.terminate()
        stub?.stop()
        try super.tearDownWithError()
    }

    /// "Use less data", so that older messages come only when they are scrolled to.
    private func launchSavingData() {
        app.launchArguments += ["-frugalOnCellular", "YES"]
        app.launch()
    }

    func testARefreshAfterOneChangeDownloadsOneChat() {
        app.launch()
        let newest = app.staticTexts[stub.title(0)]
        XCTAssertTrue(newest.waitForExistence(timeout: Self.patience))
        wait("the whole list") { self.stub.served == 200 }
        let before = stub.listAnswers.count
        let whole = stub.listAnswers.map(\.bytes).reduce(0, +)

        let title = "Kiln controller wiring, now with the new relay"
        stub.rename(3, title)
        newest.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.5))
            .press(forDuration: 0.1, thenDragTo: app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.95)),
                   withVelocity: .slow, thenHoldForDuration: 0.5)
        XCTAssertTrue(app.staticTexts[title].waitForExistence(timeout: Self.patience), "the change")

        let after = Array(stub.listAnswers.dropFirst(before))
        XCTAssertLessThanOrEqual(after.map(\.chats).max() ?? 0, 1, "one chat, not the list")
        XCTAssertTrue(after.contains { $0.chats == 1 })
        let asked = stub.calls.filter { $0.hasPrefix("/jesse/conversations?") }.dropFirst(before)
        XCTAssertTrue(asked.allSatisfy { $0.hasPrefix("/jesse/conversations?changes_since=") }, "\(asked)")
        print("SY3 list: whole \(whole) bytes, refresh \(after.map(\.bytes)) bytes")
        XCTAssertTrue(newest.exists, "and nothing else went away")
        shot("1-chats-after-a-changes-refresh")
    }

    func testALongChatOpensOnItsNewestMessagesAndOlderOnesGoAbove() {
        stub.olderPageDelay = 12
        launchSavingData()
        open()
        shot("2-long-chat-just-opened")
        XCTAssertTrue(app.textViews["composer.input"].isHittable, "ready to reply")
        XCTAssertEqual(pages, 1, "nothing older was asked for")

        // To the top, while the older page is on its way.
        let row = app.staticTexts[Self.loading]
        for _ in 0..<40 where !(row.exists && row.isHittable) { app.swipeDown(velocity: .slow) }
        XCTAssertTrue(row.isHittable, "the progress row")
        let kept = message(90)
        XCTAssertTrue(kept.exists && app.frame.contains(kept.frame))
        shot("3-older-messages-loading")
        let y = kept.frame.minY
        wait("the older page was answered") { self.pages == 2 }
        wait("the older page came") { !row.isHittable }
        RunLoop.current.run(until: Date().addingTimeInterval(2))
        shot("5-older-messages-above")
        XCTAssertEqual(kept.frame.minY, y, accuracy: 4, "what was on screen stays where it was")
        XCTAssertEqual(pages, 2, "one page, not all of them")

        app.swipeDown(velocity: .slow)
        XCTAssertTrue(message(88).exists, "and scrolling on shows them")
    }

    func testOlderMessagesThatDoNotLoadSaySoAndCanBeTriedAgain() {
        stub.drop = [.olderPages]
        launchSavingData()
        open()
        let row = app.staticTexts[Self.failed]
        let end = Date().addingTimeInterval(Self.patience)
        while !(row.exists && row.isHittable), Date() < end { app.swipeDown() }
        XCTAssertTrue(row.isHittable, "the failure is said")
        XCTAssertTrue(message(90).exists, "above the messages that did load")
        shot("4-older-messages-failed")

        stub.drop = []
        let y = message(90).frame.minY
        app.buttons["Try again"].tap()
        XCTAssertTrue(row.waitForNonExistence(timeout: Self.patience))
        // It arrives above the screen, which stays where it is; then there is more to scroll to.
        wait("the page came") { !app.staticTexts[Self.loading].isHittable }
        RunLoop.current.run(until: Date().addingTimeInterval(1))
        XCTAssertEqual(message(90).frame.minY, y, accuracy: 4)
        app.swipeDown(velocity: .slow)
        XCTAssertTrue(message(88).waitForExistence(timeout: Self.patience))
    }

    /// A newest page that folds to a few lines opens within reach of the top. With data to be
    /// saved, that is no reason to download more.
    func testAShortPageDownloadsNoMoreUntilItIsScrolled() {
        stub.isFolded = true
        launchSavingData()
        open()
        XCTAssertTrue(app.buttons["Load older messages"].isHittable, "the top is on screen")
        RunLoop.current.run(until: Date().addingTimeInterval(5))
        XCTAssertEqual(pages, 1)
        app.swipeDown(velocity: .slow)
        wait("the older page") { self.pages > 1 }
    }

    /// An older page that arrives under the finger leaves the chat where the finger took it.
    func testAPageThatArrivesDuringADragDoesNotSendTheChatBackToItsEnd() {
        stub.olderPageDelay = 4
        app.launch()
        open()
        XCTAssertEqual(pages, 1)
        let newest = message(SlowBridgeStub.longTurns - 1)
        let from = app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.3))
        let to = app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.65))
        // The next page is asked for after 4 seconds and takes 5. It is there before this ends.
        from.press(forDuration: 0.05, thenDragTo: to, withVelocity: .slow, thenHoldForDuration: 14)
        XCTAssertGreaterThan(pages, 1, "a page came meanwhile")
        XCTAssertFalse(newest.exists && newest.isHittable, "still where it was dragged to")
        XCTAssertTrue(app.buttons["Jump to latest"].exists)
    }

    /// Without "Use less data" nobody has to scroll: the rest follows, and the end stays on screen.
    func testTheRestFollowsByItselfWithoutMovingTheNewestMessage() {
        app.launch()
        open()
        let y = message(SlowBridgeStub.longTurns - 1).frame.minY
        wait("all four pages") { self.pages == 4 }
        RunLoop.current.run(until: Date().addingTimeInterval(2))
        XCTAssertEqual(message(SlowBridgeStub.longTurns - 1).frame.minY, y, accuracy: 4)
        // Asked for is not arrived: the first message is only in the last page.
        for _ in 0..<60 where !message(0).exists { app.swipeDown(velocity: .fast) }
        XCTAssertTrue(message(0).exists, "the whole chat is here")
        XCTAssertEqual(pages, 4)
    }

    // MARK: - Helpers

    private func open() {
        let row = app.staticTexts[stub.title(0)]
        XCTAssertTrue(row.waitForExistence(timeout: Self.patience))
        row.tap()
        let last = message(SlowBridgeStub.longTurns - 1)
        XCTAssertTrue(last.waitForExistence(timeout: Self.patience), "the newest message")
        RunLoop.current.run(until: Date().addingTimeInterval(1))
        XCTAssertTrue(last.isHittable, "and on screen")
    }

    /// Transcript pages asked for so far.
    private var pages: Int { stub.calls.filter { $0.contains("/transcript?last=30") }.count }

    private func message(_ n: Int) -> XCUIElement {
        app.descendants(matching: .any)
            .matching(NSPredicate(format: "label BEGINSWITH %@ OR value BEGINSWITH %@",
                                  "Step \(n):", "Step \(n):")).firstMatch
    }

    private func wait(_ what: String, _ condition: () -> Bool) {
        let end = Date().addingTimeInterval(Self.patience)
        while !condition() {
            if Date() > end { return XCTFail("timed out waiting: \(what)") }
            RunLoop.current.run(until: Date().addingTimeInterval(0.2))
        }
    }

    private func shot(_ name: String) {
        let png = app.screenshot().pngRepresentation
        let attachment = XCTAttachment(data: png, uniformTypeIdentifier: "public.png")
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
        if let dir = ProcessInfo.processInfo.environment["SY3_SHOTS_DIR"] {
            try? png.write(to: URL(fileURLWithPath: dir).appendingPathComponent("\(name).png"))
        }
    }
}
