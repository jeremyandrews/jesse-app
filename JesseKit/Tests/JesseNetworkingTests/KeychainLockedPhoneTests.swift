import XCTest
import Security
@testable import JesseNetworking

/// A Keychain that keeps each item's accessibility and enforces it: while `locked`, an item
/// readable only when unlocked answers `errSecInteractionNotAllowed`, which is what the real
/// Keychain answers a process running on a locked iPhone. Shared by the RM4 tests.
final class AccessibilityEnforcingKeychain {
    struct Item { var data: Data; var accessible: CFString }
    var items: [String: Item] = [:]
    var locked = false

    private static func isUnlockedOnly(_ a: CFString) -> Bool {
        a == kSecAttrAccessibleWhenUnlocked || a == kSecAttrAccessibleWhenUnlockedThisDeviceOnly
            || a == kSecAttrAccessibleWhenPasscodeSetThisDeviceOnly
    }

    private static func account(_ q: CFDictionary) -> String? {
        (q as NSDictionary)[kSecAttrAccount as String] as? String
    }

    func store(account: String, value: String, accessible: CFString) {
        items[account] = Item(data: Data(value.utf8), accessible: accessible)
    }

    func addItem(_ q: CFDictionary, _ out: UnsafeMutablePointer<CFTypeRef?>?) -> OSStatus {
        let d = q as NSDictionary
        guard let account = Self.account(q),
              let data = d[kSecValueData as String] as? Data else { return errSecParam }
        // The Keychain's own default when no accessibility is given.
        let accessible = (d[kSecAttrAccessible as String] as! CFString?) ?? kSecAttrAccessibleWhenUnlocked
        if locked && Self.isUnlockedOnly(accessible) { return errSecInteractionNotAllowed }
        items[account] = Item(data: data, accessible: accessible)
        return errSecSuccess
    }

    func copyItem(_ q: CFDictionary, _ out: UnsafeMutablePointer<CFTypeRef?>?) -> OSStatus {
        guard let account = Self.account(q), let item = items[account] else { return errSecItemNotFound }
        if locked && Self.isUnlockedOnly(item.accessible) { return errSecInteractionNotAllowed }
        out?.pointee = item.data as CFData
        return errSecSuccess
    }

    func deleteItem(_ q: CFDictionary) -> OSStatus {
        guard let account = Self.account(q) else { return errSecParam }
        return items.removeValue(forKey: account) == nil ? errSecItemNotFound : errSecSuccess
    }

    /// The store over this Keychain, through the three seams every build has.
    func makeStore(service: String = "com.tag1.jesse.test") -> KeychainConfigStore {
        KeychainConfigStore(service: service, add: addItem, copy: copyItem, delete: deleteItem)
    }
}

/// RM4, THE SNOOZE ROOT CAUSE. A reminder's Done and Snooze are pressed on the LOCK SCREEN
/// and the system runs them without unlocking the phone (the actions are deliberately not
/// `.authenticationRequired`). The press builds its bridge client from the pairing in the
/// Keychain — and the pairing was written readable only while unlocked, so on a locked phone
/// it read back EMPTY, the press threw `notConfigured`, and it never reached the bridge.
final class KeychainLockedPhoneTests: XCTestCase {

    func testAPairingSavedWhileUnlockedIsReadableOnALockedPhone() {
        let keychain = AccessibilityEnforcingKeychain()
        let store = keychain.makeStore()
        let pairing = JesseConfig(host: "studio", port: 8765, token: "secret-token")
        XCTAssertTrue(store.save(pairing))

        keychain.locked = true
        let read = store.load()
        XCTAssertEqual(read.normalizedHost, "studio",
                       "a lock-screen reminder press must still know which bridge to call")
        XCTAssertEqual(read.token, "secret-token",
                       "a lock-screen reminder press must still be able to authenticate")
        XCTAssertTrue(read.isConfigured)
    }
}
