import XCTest
@testable import Jesse_Mac

/// The Mac Bridge ops footer. Most bridges have no Bridge ops service, so a pairing link
/// fills these fields only when it carries them, and blank is a supported answer.
final class MacSettingsCopyTests: XCTestCase {
    func testTheBridgeOpsFooterSaysTheLinkFillsTheFieldsOnlyWhenItCarriesThem() {
        let text = MacSettingsView.bridgeOpsFieldsFooter
        XCTAssertTrue(text.contains("If your pairing link includes these"))
        XCTAssertTrue(text.contains("leave them blank"))
        XCTAssertFalse(text.localizedCaseInsensitiveContains("sentinel"))
    }
}
