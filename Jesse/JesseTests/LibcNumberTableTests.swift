import XCTest
@testable import Jesse

/// The launch crash of 2026-12-30: libc builds its powers of five table on first use and is
/// not safe when two threads do that together, which the launch's HealthKit queries did.
/// So what is checked, on the real app process hosting these tests, is that the numbers which
/// fill the whole table had been formatted when `JesseApp.init` began. The exact text is
/// compared because the size of the numbers matters: a small one builds only part of the
/// table. Nothing here calls `build()`.
@MainActor
final class LibcNumberTableTests: XCTestCase {

    func testTheTableIsBuiltBeforeTheAppStarts() {
        XCTAssertEqual(JesseApp.numbersFormattedFirst,
                       ["1.2345678901234567e+300", "1.2345678901234568e-300"],
                       "both ends of Double's range must be formatted before JesseApp.init")
    }
}
