import Foundation

/// What a conversation says about its transcript not being there, if anything. An empty chat with
/// no reason given looks like a chat that was lost.
enum TranscriptNotice: Equatable {
    case loading
    /// In place of an empty screen, with Try again.
    case failedEmpty
    /// One small line above the messages this phone already holds.
    case failedLine

    static let loadingText = "Loading this chat…"
    static let failedText = "Could not load this chat"
    static let retryText = "Try again"
    /// The row above the oldest message here, while the ones before it are not here yet.
    static let olderLoadingText = "Loading older messages…"
    static let olderFailedText = "Could not load older messages"
    /// The same row while data is being saved and nobody has scrolled: nothing is on its way.
    static let olderWaitingText = "Load older messages"

    /// While a turn is running its own progress is what an empty screen is about, so a load says
    /// nothing then and a failure takes only the small line.
    static func decide(_ state: RunCoordinator.TranscriptLoadState?,
                       isEmpty: Bool, running: Bool) -> TranscriptNotice? {
        switch state {
        case nil: return nil
        case .loading: return isEmpty && !running ? .loading : nil
        case .failed: return isEmpty && !running ? .failedEmpty : .failedLine
        }
    }
}
