import XCTest
@testable import Jesse

/// What the iPhone's own sentences promise, checked against what the code does.
///
/// Each sentence here makes a claim the app has to keep. A conversation list banner that
/// said every message waits was wrong for lookups this iPhone answers from the vault; a
/// Bridge ops footer that said pairing fills the fields was wrong for a bridge with no
/// Bridge ops service; a backfill footer that said to start unlocked left out that the run
/// stops when the phone locks. And a status row that always reads the same normal value
/// tells nobody anything.
final class SettingsCopyTests: XCTestCase {

    // MARK: - Sentences

    func testTheOfflineBannerPromisesNothingAboutDelivery() {
        let text = ThreadListView.offlineBannerText
        XCTAssertEqual(text, "Can't reach Jesse. Check that your Mac is on and connected.")
        // A lookup the vault can answer is answered at once, so no blanket promise to wait.
        XCTAssertFalse(text.localizedCaseInsensitiveContains("wait"))
    }

    func testTheBridgeOpsFooterSaysPairingFillsTheFieldsOnlyWhenItCarriesThem() {
        let text = SettingsView.bridgeOpsFieldsFooter
        XCTAssertTrue(text.contains("If your pairing code includes these"))
        XCTAssertTrue(text.contains("leave them blank"))
        XCTAssertFalse(text.localizedCaseInsensitiveContains("sentinel"))
    }

    func testTheArchiveFooterKeepsThePhoneUnlockedForTheWholeBackfill() {
        let text = HealthArchiveSettingsSection.footer
        XCTAssertTrue(text.contains("Keep this iPhone unlocked and charging, with Jesse open, until the first backfill finishes."))
        XCTAssertFalse(text.contains("Start the first backfill with"),
                       "an instruction for the start alone: a lock mid-run stops the backfill")
    }

    // MARK: - Location status rows

    private func attempt(_ reason: LocationUnavailableReason?) -> LocationAttemptRecord {
        LocationAttemptRecord(requested: .coarse, achieved: reason == nil ? .coarse : nil,
                              accuracyMeters: reason == nil ? 120 : nil, elapsed: 0.4,
                              reason: reason, servedFromCache: false,
                              at: Date(timeIntervalSince1970: 0))
    }

    private func labels(_ rows: [LocationStatusRows.Row]) -> [String] { rows.map(\.label) }

    func testTheNormalStateShowsNoStatusRows() {
        // Allowed while in use, full accuracy, no attempt yet or one that worked.
        for last in [nil, attempt(nil)] {
            XCTAssertEqual(LocationStatusRows.rows(permission: "While Using the App",
                                                   permissionIsNormal: true, authorized: true,
                                                   fullAccuracy: true, last: last), [])
        }
        // Not asked yet: the Allow button already answers it, and accuracy is moot.
        XCTAssertEqual(LocationStatusRows.rows(permission: "Not asked yet",
                                               permissionIsNormal: true, authorized: false,
                                               fullAccuracy: false, last: nil), [])
    }

    func testAPermissionThatIsOffOrUnusualIsShown() {
        let rows = LocationStatusRows.rows(permission: "Denied", permissionIsNormal: false,
                                           authorized: false, fullAccuracy: false, last: nil)
        XCTAssertEqual(rows, [LocationStatusRows.Row(label: "Permission", value: "Denied")])
    }

    func testReducedAccuracyIsShownOnlyWhileAuthorized() {
        XCTAssertEqual(labels(LocationStatusRows.rows(permission: "While Using the App",
                                                      permissionIsNormal: true, authorized: true,
                                                      fullAccuracy: false, last: nil)),
                       ["Full accuracy"])
        XCTAssertEqual(LocationStatusRows.rows(permission: "While Using the App",
                                               permissionIsNormal: true, authorized: true,
                                               fullAccuracy: false, last: nil).first?.value,
                       "Reduced")
    }

    func testOnlyAFailedAttemptIsShownAndNotOneTheSwitchPrevented() {
        let failed = LocationStatusRows.rows(permission: "While Using the App",
                                             permissionIsNormal: true, authorized: true,
                                             fullAccuracy: true, last: attempt(.timedOut))
        XCTAssertEqual(labels(failed), ["Last attempt"])
        XCTAssertEqual(failed.first?.value, LocationAttemptLog.summary(attempt(.timedOut)))

        XCTAssertEqual(LocationStatusRows.rows(permission: "While Using the App",
                                               permissionIsNormal: true, authorized: true,
                                               fullAccuracy: true, last: attempt(.featureOff)), [])
    }
}
