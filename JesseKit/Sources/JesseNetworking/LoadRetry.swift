import Foundation

/// The schedule a failed list or transcript load tries itself again on: after 2, 5 and 15
/// seconds, then no more until something asks.
@MainActor
public final class LoadRetry {
    // A @MainActor class's synthesized deinit is MainActor-isolated; a unit-test host releases
    // off the main actor and would abort. Same pattern as the reachability model.
    nonisolated deinit {}

    public static let delays: [TimeInterval] = [2, 5, 15]

    private var used = 0
    private var wait: Task<Void, Never>?
    private let sleep: @MainActor (TimeInterval) async -> Void

    public init(sleep: @escaping @MainActor (TimeInterval) async -> Void) {
        self.sleep = sleep
    }

    /// Wait for the next try. False, at once, when the schedule is spent.
    public func waitForNextTry() async -> Bool {
        guard used < Self.delays.count else { return false }
        let delay = Self.delays[used]
        used += 1
        let wait = Task { await sleep(delay) }
        self.wait = wait
        await wait.value
        self.wait = nil
        return true
    }

    /// Something succeeded: the next failure starts the schedule over.
    public func reset() { used = 0 }

    /// Someone asked, or the network came back: start over, and end a wait in progress now.
    public func restart() {
        used = 0
        wait?.cancel()
    }
}
