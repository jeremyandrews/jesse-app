import XCTest
import Security
@testable import JesseNetworking

extension AccessibilityEnforcingKeychain {
    func updateItem(_ q: CFDictionary, _ attrs: CFDictionary) -> OSStatus {
        guard !items.isEmpty else { return errSecItemNotFound }
        if locked { return errSecInteractionNotAllowed }
        guard let accessible = (attrs as NSDictionary)[kSecAttrAccessible as String] else {
            return errSecParam
        }
        for key in items.keys { items[key]?.accessible = accessible as! CFString }
        return errSecSuccess
    }

    /// The store with the update seam as well, which `upgradeAccessibility` needs.
    func makeUpgradableStore() -> KeychainConfigStore {
        KeychainConfigStore(service: "com.tag1.jesse.test", add: addItem, copy: copyItem,
                            delete: deleteItem, update: updateItem)
    }
}

/// A pairing saved by a build before RM4 is still readable only while unlocked, and the fix
/// for new saves does nothing for it. `upgradeAccessibility` moves it, values untouched.
final class KeychainAccessibilityUpgradeTests: XCTestCase {

    func testAnOlderPairingIsMovedToTheClassALockedPhoneCanRead() {
        let keychain = AccessibilityEnforcingKeychain()
        for (account, value) in [("host", "studio"), ("port", "8765"), ("token", "secret-token")] {
            keychain.store(account: account, value: value,
                           accessible: kSecAttrAccessibleWhenUnlockedThisDeviceOnly)
        }
        let store = keychain.makeUpgradableStore()
        keychain.locked = true
        XCTAssertFalse(store.load().isConfigured, "the defect: an older pairing reads empty when locked")

        keychain.locked = false
        XCTAssertTrue(store.upgradeAccessibility())
        keychain.locked = true
        let read = store.load()
        XCTAssertEqual(read.normalizedHost, "studio")
        XCTAssertEqual(read.token, "secret-token")
        XCTAssertEqual(read.effectivePort, 8765)
    }

    /// Still bound to this device: never in a backup, never moved to another phone.
    func testEveryItemStaysThisDeviceOnly() {
        let keychain = AccessibilityEnforcingKeychain()
        let store = keychain.makeUpgradableStore()
        XCTAssertTrue(store.save(JesseConfig(host: "studio", port: 8765, token: "t")))
        XCTAssertTrue(store.upgradeAccessibility())
        XCTAssertEqual(keychain.items.count, 3)
        for item in keychain.items.values {
            XCTAssertEqual(item.accessible, kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly)
        }
    }

    func testAnUnpairedAppHasNothingToUpgrade() {
        XCTAssertTrue(AccessibilityEnforcingKeychain().makeUpgradableStore().upgradeAccessibility())
    }

    func testALockedPhoneCannotUpgradeAndSaysSo() {
        let keychain = AccessibilityEnforcingKeychain()
        keychain.store(account: "token", value: "t", accessible: kSecAttrAccessibleWhenUnlockedThisDeviceOnly)
        keychain.locked = true
        XCTAssertFalse(keychain.makeUpgradableStore().upgradeAccessibility())
    }
}
