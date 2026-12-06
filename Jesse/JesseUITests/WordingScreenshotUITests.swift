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
/// - `testUW1OnlineScreens`: Settings, page by page, and the quick log sheet. Bridge running.
/// - `testUW1OfflineScreens`: the Today chip, the conversation list banner and the composer's
///   unreachable notice. Run after the online phase (so the day is cached), bridge stopped.
final class WordingScreenshotUITests: XCTestCase {

    private var env: [String: String] { ProcessInfo.processInfo.environment }

    override func setUpWithError() throws {
        try super.setUpWithError()
        continueAfterFailure = true
        guard env["UW1_BRIDGE"] != nil else {
            throw XCTSkip("screenshots are taken only with UW1_BRIDGE set")
        }
    }

    private func shot(_ name: String) {
        let png = XCUIScreen.main.screenshot().pngRepresentation
        let attachment = XCTAttachment(data: png, uniformTypeIdentifier: "public.png")
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
        if let dir = env["UW1_SHOTS_DIR"] {
            try? png.write(to: URL(fileURLWithPath: dir).appendingPathComponent("\(name).png"))
        }
    }

    private func launch() -> XCUIApplication {
        let app = XCUIApplication()
        app.launchEnvironment["JESSE_UITEST_BRIDGE"] = env["UW1_BRIDGE"]
        app.launchEnvironment["JESSE_MUTE"] = "1"
        app.launch()
        return app
    }

    /// Settings, one screen at a time from the top, each scroll a held drag so the form stops
    /// where the finger does. The pages are stitched into the full page shot afterwards.
    func testUW1OnlineScreens() throws {
        let app = launch()
        // Open the day once, so the offline phase has it cached.
        let today = app.tabBars.buttons["Today"]
        XCTAssertTrue(today.waitForExistence(timeout: 30))
        today.tap()
        let item = app.descendants(matching: .any)
            .matching(NSPredicate(format: "label CONTAINS %@", "Water the balcony herbs")).firstMatch
        XCTAssertTrue(item.waitForExistence(timeout: 30), "the scratch day")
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
            shot(String(format: "settings-page-%02d", page))
            let start = form.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.82))
            let end = form.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.32))
            start.press(forDuration: 0.05, thenDragTo: end, withVelocity: .slow,
                        thenHoldForDuration: 0.6)
            sleep(1)
        }
        app.navigationBars["Settings"].buttons["Cancel"].tap()

        // The quick log sheet, from the Health tab, if the tab offers it with this vault.
        let health = app.tabBars.buttons["Health"]
        if health.waitForExistence(timeout: 10) {
            health.tap()
            let quickLog = app.buttons["Quick log"]
            if quickLog.waitForExistence(timeout: 20) {
                quickLog.tap()
                let meal = app.buttons["Meal"]
                if meal.waitForExistence(timeout: 10) {
                    meal.tap()
                    sleep(1)
                    shot("quick-log")
                }
            } else {
                shot("health-tab")
            }
        }
    }

    /// The bridge is stopped. Tick one invented item, then the conversation list and a
    /// composer with an unsent draft.
    func testUW1OfflineScreens() throws {
        let app = launch()
        let today = app.tabBars.buttons["Today"]
        XCTAssertTrue(today.waitForExistence(timeout: 30))
        today.tap()
        let item = app.descendants(matching: .any)
            .matching(NSPredicate(format: "label CONTAINS %@", "Water the balcony herbs")).firstMatch
        XCTAssertTrue(item.waitForExistence(timeout: 30), "the cached day")
        let box = app.buttons.matching(NSPredicate(format: "label == %@", "Not completed")).element(boundBy: 1)
        if box.waitForExistence(timeout: 10) { box.tap() }
        let plain = app.buttons["Done, no note"]
        if plain.waitForExistence(timeout: 5) { plain.tap() }
        sleep(3)
        shot("today-offline-tick")

        let chats = app.tabBars.buttons["Chats"]
        chats.tap()
        sleep(3)
        shot("chats-offline")

        let compose = app.navigationBars.buttons["New conversation"]
        XCTAssertTrue(compose.waitForExistence(timeout: 10))
        compose.tap()
        let composer = app.textViews["composer.input"]
        XCTAssertTrue(composer.waitForExistence(timeout: 20))
        composer.tap()
        composer.typeText("Remind me to oil the bike chain")
        sleep(3)
        shot("composer-offline")
    }
}
