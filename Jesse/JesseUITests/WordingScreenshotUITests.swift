import Foundation
import XCTest

/// Before and after screenshots of the screens whose wording UW1 changed, against a scratch
/// bridge, in the simulator.
///
/// Skipped unless the run asks for it: pass `TEST_RUNNER_UW1_BRIDGE=host,port,token` and
/// `TEST_RUNNER_UW1_SHOTS_DIR=<dir>` on the `xcodebuild test` line, so the gate never runs it.
/// Point it at a scratch bridge serving a scratch vault of invented notes, never the live one.
/// Nothing here sends a message: the offline phase ticks one invented Today item while the
/// bridge is stopped, and types into a composer without pressing Send.
///
/// - `testUW1OnlineScreens`: Today, Settings page by page, and the quick log sheet. Bridge
///   running.
/// - `testUW1OfflineScreens`: the Today chip and the conversation list banner. Run after the
///   online phase (so the day is cached), bridge stopped.
/// - `testUW1OfflineComposer`: a conversation with a typed draft and the unreachable notice.
///   Bridge stopped; also needs `TEST_RUNNER_UW1_VAULT=<scratch vault folder>`, which is
///   handed to the app as its vault folder so the notice has a capture to offer.
///
/// Each screenshot is taken only once the state it is meant to show is on screen; a run
/// that cannot reach that state fails rather than saving a picture of something else.
final class WordingScreenshotUITests: XCTestCase {

    private var env: [String: String] { ProcessInfo.processInfo.environment }

    override func setUpWithError() throws {
        try super.setUpWithError()
        continueAfterFailure = false
        guard env["UW1_BRIDGE"] != nil else {
            throw XCTSkip("screenshots are taken only with UW1_BRIDGE set")
        }
    }

    /// Saves `png` (or a fresh capture) as `<name>.png` and attaches it to the result.
    private func shot(_ name: String, png given: Data? = nil) {
        let png = given ?? XCUIScreen.main.screenshot().pngRepresentation
        let attachment = XCTAttachment(data: png, uniformTypeIdentifier: "public.png")
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
        if let dir = env["UW1_SHOTS_DIR"] {
            try? png.write(to: URL(fileURLWithPath: dir).appendingPathComponent("\(name).png"))
        }
    }

    private func launch(arguments: [String] = []) -> XCUIApplication {
        let app = XCUIApplication()
        app.launchEnvironment["JESSE_UITEST_BRIDGE"] = env["UW1_BRIDGE"]
        app.launchEnvironment["JESSE_MUTE"] = "1"
        app.launchArguments += arguments
        app.launch()
        return app
    }

    /// The scratch day's item every phase keys on.
    private func scratchItem(_ app: XCUIApplication) -> XCUIElement {
        app.descendants(matching: .any)
            .matching(NSPredicate(format: "label CONTAINS %@", "Water the balcony herbs")).firstMatch
    }

    /// Today, then Settings one screen at a time from the top, each scroll a held drag so
    /// the form stops where the finger does. The pages are stitched into the full page shot
    /// afterwards.
    func testUW1OnlineScreens() throws {
        let app = launch()
        // Open the day once, so the offline phase has it cached.
        let today = app.tabBars.buttons["Today"]
        XCTAssertTrue(today.waitForExistence(timeout: 30))
        today.tap()
        XCTAssertTrue(scratchItem(app).waitForExistence(timeout: 30), "the scratch day")
        sleep(2)
        shot("today-online")
        let chats = app.tabBars.buttons["Chats"]
        XCTAssertTrue(chats.waitForExistence(timeout: 30))
        chats.tap()
        let gear = app.navigationBars.buttons["Settings"]
        XCTAssertTrue(gear.waitForExistence(timeout: 30))
        gear.tap()
        XCTAssertTrue(app.navigationBars["Settings"].waitForExistence(timeout: 10))
        // Let the model list and the bridge version load.
        sleep(6)
        let form = app.collectionViews.firstMatch
        XCTAssertTrue(form.waitForExistence(timeout: 10))
        var previous = Data()
        for page in 1...30 {
            let png = XCUIScreen.main.screenshot().pngRepresentation
            if png == previous { break }
            previous = png
            shot(String(format: "settings-page-%02d", page), png: png)
            let start = form.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.82))
            let end = form.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.32))
            start.press(forDuration: 0.05, thenDragTo: end, withVelocity: .slow,
                        thenHoldForDuration: 0.6)
            sleep(1)
        }
        app.navigationBars["Settings"].buttons["Cancel"].tap()

        // The quick log sheet, from the Health tab.
        let health = app.tabBars.buttons["Health"]
        XCTAssertTrue(health.waitForExistence(timeout: 10))
        health.tap()
        let quickLog = app.buttons["Quick log"]
        XCTAssertTrue(quickLog.waitForExistence(timeout: 20))
        quickLog.tap()
        let meal = app.buttons["Meal"]
        XCTAssertTrue(meal.waitForExistence(timeout: 10))
        meal.tap()
        let field = app.staticTexts.matching(NSPredicate(format: "label BEGINSWITH %@", "Log a meal"))
            .firstMatch
        XCTAssertTrue(field.waitForExistence(timeout: 10), "the quick log sheet")
        sleep(1)
        shot("quick-log")
    }

    /// The bridge is stopped. Tick the scratch item's own box, then the conversation list.
    func testUW1OfflineScreens() throws {
        let app = launch()
        let today = app.tabBars.buttons["Today"]
        XCTAssertTrue(today.waitForExistence(timeout: 30))
        today.tap()
        let item = scratchItem(app)
        XCTAssertTrue(item.waitForExistence(timeout: 30), "the cached day")

        // The box on the same row as the item: the unticked box nearest it vertically.
        let boxes = app.buttons.matching(NSPredicate(format: "label == %@", "Not completed"))
            .allElementsBoundByIndex
        let box = try XCTUnwrap(boxes.min { abs($0.frame.midY - item.frame.midY)
                                            < abs($1.frame.midY - item.frame.midY) })
        XCTAssertLessThan(abs(box.frame.midY - item.frame.midY), 60,
                          "no unticked box on the scratch item's row")
        box.tap()
        let plain = app.buttons["Done, no note"]
        if plain.waitForExistence(timeout: 5) { plain.tap() }
        // The chip's VoiceOver label, the same before and after the wording pass.
        let chip = app.descendants(matching: .any)
            .matching(NSPredicate(format: "label == %@", "Saved offline, waiting to send")).firstMatch
        XCTAssertTrue(chip.waitForExistence(timeout: 15), "the tick was not saved offline")
        sleep(2)
        shot("today-offline-tick")

        let chats = app.tabBars.buttons["Chats"]
        chats.tap()
        let banner = app.staticTexts.matching(NSPredicate(format: "label BEGINSWITH %@", "Can")).firstMatch
        XCTAssertTrue(banner.waitForExistence(timeout: 15), "the unreachable banner")
        sleep(1)
        shot("chats-offline")
    }

    /// The bridge is stopped and the scratch vault is the app's vault folder: a new
    /// conversation with a typed draft shows the unreachable notice and its capture button.
    func testUW1OfflineComposer() throws {
        let vault = try XCTUnwrap(env["UW1_VAULT"], "UW1_VAULT names the scratch vault folder")
        let bookmark = try URL(fileURLWithPath: vault, isDirectory: true)
            .bookmarkData(options: [], includingResourceValuesForKeys: nil, relativeTo: nil)
        let hex = bookmark.map { String(format: "%02x", $0) }.joined()
        // The argument domain: this launch only, nothing written to the app's preferences.
        let app = launch(arguments: ["-jesse.vault.folderBookmark", "<\(hex)>"])

        let compose = app.navigationBars.buttons["New conversation"]
        XCTAssertTrue(compose.waitForExistence(timeout: 30))
        compose.tap()
        let composer = app.textViews["composer.input"]
        XCTAssertTrue(composer.waitForExistence(timeout: 20))
        composer.tap()
        composer.typeText("Remind me to oil the bike chain")
        XCTAssertTrue(app.buttons["composer.captureToInbox"].waitForExistence(timeout: 30),
                      "the unreachable notice and its capture button")
        sleep(2)
        shot("composer-offline")
    }
}
