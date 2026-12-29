import XCTest
@testable import JesseNetworking

/// The schedule a failed list or transcript load tries itself again on.
@MainActor
final class LoadRetryTests: XCTestCase {

    func testItWaitsTwoFiveAndFifteenSecondsThenGivesUp() async {
        var waits: [TimeInterval] = []
        let retry = LoadRetry { waits.append($0) }
        for _ in 0..<3 {
            let again = await retry.waitForNextTry()
            XCTAssertTrue(again)
        }
        let spent = await retry.waitForNextTry()
        XCTAssertFalse(spent)
        XCTAssertEqual(waits, [2, 5, 15])
    }

    /// A pull, a new foreground or a recovered network: the wait in progress ends now, and the
    /// whole schedule is available again.
    func testARestartEndsTheWaitAndStartsTheScheduleOver() async {
        var waits: [TimeInterval] = []
        let retry = LoadRetry { seconds in
            waits.append(seconds)
            if waits.count == 1 { try? await Task.sleep(for: .seconds(600)) }
        }
        let waiting = Task { await retry.waitForNextTry() }
        while waits.isEmpty { await Task.yield() }
        retry.restart()
        let again = await waiting.value
        XCTAssertTrue(again)
        _ = await retry.waitForNextTry()
        XCTAssertEqual(waits, [2, 2], "and the next failure waits 2 seconds again")
    }
}
