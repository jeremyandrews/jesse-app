import XCTest
@testable import Jesse

/// The launch crash of 2026-12-30: libc builds its powers of five table on first use and is
/// not safe when two threads do that together, which the launch's HealthKit queries did.
/// The defect is a matter of ORDER at process start, so that is what is checked, on the real
/// app process hosting these tests. Nothing here calls `build()`.
@MainActor
final class LibcNumberTableTests: XCTestCase {

    func testTheTableIsBuiltBeforeTheAppStarts() {
        XCTAssertTrue(JesseApp.numberTableWasBuiltFirst,
                      "libc's number table must be built before JesseApp.init, while the process has one thread")
    }
}
