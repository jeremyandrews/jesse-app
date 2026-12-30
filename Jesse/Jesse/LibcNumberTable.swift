import Foundation

/// Builds libc's table of powers of five before the app has a second thread.
///
/// libc formats and parses floating point numbers with a table it builds on first use
/// (`__pow5mult_D2A`, reached from `printf`, `String(format:)`, `NSPredicate`'s description
/// and `strtod`). It publishes each new entry before it clears that entry's `next` pointer,
/// and a reader takes no lock, so two threads that both need the table for the first time
/// can leave one of them following a stale pointer. That crashed launches on 2026-12-30:
/// `VitalsSync` starts seven HealthKit queries at once, and HealthKit logs each query's
/// date predicate, which formats a date with `%f`, on the thread that starts it.
///
/// An entry is never changed or freed once built, so a table built in full by one thread is
/// safe for every thread after it. Guarding the queries instead would leave every other
/// formatter in the process able to lose the same race.
enum LibcNumberTable {
    /// True once `build()` has run in this process.
    private(set) static var isBuilt = false

    /// Formats the two ends of `Double`'s range at full precision. Each needs a power of
    /// five of about 300, and building that entry builds all the smaller ones.
    /// `vsnprintf` rather than `String(format:)`, to touch nothing but libc this early.
    static func build() {
        var buffer = [CChar](repeating: 0, count: 64)
        for value in [1.2345678901234567e300, 1.2345678901234567e-300] {
            _ = withVaList([value]) { vsnprintf(&buffer, buffer.count, "%.17g", $0) }
        }
        isBuilt = true
    }
}
