import Foundation
import XCTest

/// Screenshots of the Reminders surface (RM4) against a bridge serving a seeded reminders
/// store: Needs attention on the Today tab, the Snooze choices, and All reminders.
///
/// Skipped unless the run asks for it: pass `TEST_RUNNER_RM4_BRIDGE=host,port,token` on the
/// `xcodebuild test` command line, so the gate never runs it. Point it at a scratch bridge
/// with a seeded store, never the live one: the test presses nothing, but the app it drives
/// is connected to whatever bridge it is given.
///
/// - `RM4_SHOTS_DIR`: where the PNGs are written (they are attached to the result too).
/// - `RM4_ATTENTION_TEXT`: the text of a fired reminder, used to know the section has drawn.
/// - `RM4_ATTENTION_ID`: that reminder's id, whose Snooze menu is opened.
final class RemindersScreenshotUITests: XCTestCase {

    private var env: [String: String] { ProcessInfo.processInfo.environment }

    override func setUpWithError() throws {
        try super.setUpWithError()
        continueAfterFailure = false
        guard env["RM4_BRIDGE"] != nil else {
            throw XCTSkip("screenshots are taken only with RM4_BRIDGE set")
        }
    }

    private func shot(_ name: String) {
        let png = XCUIScreen.main.screenshot().pngRepresentation
        let attachment = XCTAttachment(data: png, uniformTypeIdentifier: "public.png")
        attachment.name = name
        attachment.lifetime = .keepAlways
        add(attachment)
        if let dir = env["RM4_SHOTS_DIR"] {
            try? png.write(to: URL(fileURLWithPath: dir).appendingPathComponent("\(name).png"))
        }
    }

    private func element(_ app: XCUIApplication, containing text: String) -> XCUIElement {
        app.descendants(matching: .any)
            .matching(NSPredicate(format: "label CONTAINS %@", text)).firstMatch
    }

    func testTheRemindersSurface() throws {
        let text = try XCTUnwrap(env["RM4_ATTENTION_TEXT"])
        let id = try XCTUnwrap(env["RM4_ATTENTION_ID"])

        let app = XCUIApplication()
        app.launchEnvironment["JESSE_UITEST_BRIDGE"] = env["RM4_BRIDGE"]
        app.launchEnvironment["JESSE_MUTE"] = "1"
        app.launch()

        let today = app.tabBars.buttons["Today"]
        XCTAssertTrue(today.waitForExistence(timeout: 30))
        today.tap()
        XCTAssertTrue(element(app, containing: text).waitForExistence(timeout: 30),
                      "Needs attention has drawn")
        shot("rm4-iphone-1-today-needs-attention")

        let snooze = app.buttons["reminder.snooze.\(id)"].firstMatch
        XCTAssertTrue(snooze.waitForExistence(timeout: 10))
        snooze.tap()
        XCTAssertTrue(app.buttons["Tomorrow 09:00"].waitForExistence(timeout: 10),
                      "the Snooze choices are up")
        shot("rm4-iphone-2-snooze-choices")
        // Dismiss the menu without choosing: tap well away from it.
        app.coordinate(withNormalizedOffset: CGVector(dx: 0.5, dy: 0.6)).tap()
        XCTAssertTrue(app.buttons["Tomorrow 09:00"].waitForNonExistence(timeout: 10))

        // The toolbar's bell: All reminders, reachable whether or not anything needs you.
        let open = app.buttons["reminders.open"].firstMatch
        XCTAssertTrue(open.waitForExistence(timeout: 10))
        open.tap()
        XCTAssertTrue(element(app, containing: "Upcoming").waitForExistence(timeout: 10),
                      "All reminders is up")
        // Let the list's own load land.
        _ = element(app, containing: "Every Mon, Thu").waitForExistence(timeout: 10)
        shot("rm4-iphone-3-all-reminders")

        // The rest of the page, for the full-page picture.
        app.swipeUp()
        shot("rm4-iphone-4-all-reminders-scrolled")
    }

    /// RM5: one reminder's own screen (its notes, the add field, its actions), a row with its
    /// note count, and Discuss staged with the reminder attached. Presses nothing and sends
    /// nothing: Discuss stages, and the sheet is dismissed unsent.
    ///
    /// - `RM5_NOTED_TEXT` / `RM5_NOTED_ID`: a fired reminder that has notes.
    func testOneReminderItsNotesAndDiscuss() throws {
        let text = try XCTUnwrap(env["RM5_NOTED_TEXT"])
        let id = try XCTUnwrap(env["RM5_NOTED_ID"])

        let app = XCUIApplication()
        app.launchEnvironment["JESSE_UITEST_BRIDGE"] = env["RM4_BRIDGE"]
        app.launchEnvironment["JESSE_MUTE"] = "1"
        app.launch()

        let today = app.tabBars.buttons["Today"]
        XCTAssertTrue(today.waitForExistence(timeout: 30))
        today.tap()
        let row = app.buttons["reminder.open.\(id)"].firstMatch
        XCTAssertTrue(row.waitForExistence(timeout: 30), "Needs attention has drawn")
        XCTAssertTrue(element(app, containing: "3 notes").waitForExistence(timeout: 10),
                      "the row shows its note count")
        shot("rm5-iphone-1-row-with-note-count")

        row.tap()
        XCTAssertTrue(app.descendants(matching: .any)["reminder.detail"].firstMatch
                        .waitForExistence(timeout: 10), "the reminder's own screen is up")
        XCTAssertTrue(element(app, containing: text).waitForExistence(timeout: 10))
        shot("rm5-iphone-2-detail")
        app.swipeUp()
        XCTAssertTrue(app.descendants(matching: .any)["reminder.note.field"].firstMatch
                        .waitForExistence(timeout: 10))
        shot("rm5-iphone-3-detail-scrolled")
        app.swipeDown()

        let discuss = app.buttons["reminder.discuss.\(id)"].firstMatch
        XCTAssertTrue(discuss.waitForExistence(timeout: 10))
        discuss.tap()
        XCTAssertTrue(element(app, containing: "Asking about").waitForExistence(timeout: 10),
                      "Discuss is staged with the reminder attached")
        shot("rm5-iphone-4-discuss")
    }
}
