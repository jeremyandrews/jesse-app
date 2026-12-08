import XCTest
import Security
@testable import Jesse

/// (Low) `ConfigStore.write` ignored `SecItemAdd`'s `OSStatus`, so a locked
/// Keychain (or a missing entitlement) silently lost the token. `save` now reports
/// whether every field persisted. Driven through the injectable `addItem` seam so
/// no real Keychain is touched.
@MainActor
final class ConfigStoreKeychainTests: XCTestCase {

    private var savedUpgradeDefaults: UserDefaults?

    override func setUp() {
        super.setUp()
        // A scratch suite, so whether this host has run the upgrade before is not the test's
        // starting point.
        savedUpgradeDefaults = ConfigStore.upgradeDefaults
        ConfigStore.upgradeDefaults = UserDefaults(suiteName: "ConfigStoreKeychainTests.\(UUID().uuidString)")!
    }

    override func tearDown() {
        ConfigStore.addItem = SecItemAdd   // restore the real Keychain add
        ConfigStore.updateItem = SecItemUpdate
        if let savedUpgradeDefaults { ConfigStore.upgradeDefaults = savedUpgradeDefaults }
        super.tearDown()
    }

    func testSaveReportsFailureWhenKeychainAddFails() {
        ConfigStore.addItem = { _, _ in errSecMissingEntitlement }  // a locked/denied write
        let ok = ConfigStore.save(JesseConfig(host: "laptop", port: 8765, token: "tok"))
        XCTAssertFalse(ok, "a Keychain add failure must be surfaced, not silently ignored")
    }

    func testSaveReportsSuccessWhenKeychainAddSucceeds() {
        ConfigStore.addItem = { _, _ in errSecSuccess }
        let ok = ConfigStore.save(JesseConfig(host: "laptop", port: 8765, token: "tok"))
        XCTAssertTrue(ok, "all writes succeeded → save reports success")
    }

    /// Every Keychain add must pin accessibility to
    /// `kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly`, so the bearer token is neither
    /// backup-eligible nor device-migratable. Asserted against the exact add dict the
    /// store passes to `SecItemAdd`, via the injectable seam. (RM4 moved it from
    /// `WhenUnlockedThisDeviceOnly`: a reminder's Done or Snooze runs on a LOCKED phone,
    /// and read an empty pairing. `ThisDeviceOnly`, the property this test exists for, is
    /// unchanged.)
    func testEveryAddPinsThisDeviceOnlyAccessibility() {
        var addedAttributes: [[String: Any]] = []
        ConfigStore.addItem = { query, _ in
            addedAttributes.append(query as! [String: Any])
            return errSecSuccess
        }
        _ = ConfigStore.save(JesseConfig(host: "laptop", port: 8765, token: "tok"))

        XCTAssertFalse(addedAttributes.isEmpty, "the save must perform at least one add")
        for attrs in addedAttributes {
            let accessible = attrs[kSecAttrAccessible as String]
            XCTAssertNotNil(accessible, "every add must set kSecAttrAccessible")
            XCTAssertEqual(accessible as! CFString,
                           kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly,
                           "the token must be this-device-only (not backup-eligible, not migratable) and readable on a locked phone")
        }
    }

    /// The app's upgrade asks the Keychain to move every item of ITS service, and only that
    /// service, to the locked-readable class.
    func testTheUpgradeMovesTheAppsOwnServiceToTheLockedReadableClass() {
        var calls: [([String: Any], [String: Any])] = []
        ConfigStore.updateItem = { query, attrs in
            calls.append((query as! [String: Any], attrs as! [String: Any]))
            return errSecSuccess
        }
        XCTAssertTrue(ConfigStore.upgradeKeychainAccessibility())
        XCTAssertEqual(calls.count, 1)
        XCTAssertEqual(calls.first?.0[kSecAttrService as String] as? String, "com.tag1.jesse")
        XCTAssertEqual(calls.first?.1[kSecAttrAccessible as String] as! CFString,
                       kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly)
    }

    /// Once the Keychain has taken the upgrade, a later activation does not ask again; a
    /// failed one is tried again on the next.
    func testTheUpgradeRunsOnceAfterItSucceeds() {
        var calls = 0
        ConfigStore.updateItem = { _, _ in
            calls += 1
            return calls == 1 ? errSecInteractionNotAllowed : errSecSuccess
        }
        XCTAssertFalse(ConfigStore.upgradeKeychainAccessibility(), "a locked Keychain refused it")
        XCTAssertTrue(ConfigStore.upgradeKeychainAccessibility())
        XCTAssertTrue(ConfigStore.upgradeKeychainAccessibility())
        XCTAssertTrue(ConfigStore.upgradeKeychainAccessibility())
        XCTAssertEqual(calls, 2, "tried again after the failure, then never again")
    }
}
