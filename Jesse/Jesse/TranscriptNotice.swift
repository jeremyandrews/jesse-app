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

    /// Nothing while a turn is running: its own progress is what the screen is about then.
    static func decide(_ state: RunCoordinator.TranscriptLoadState?,
                       isEmpty: Bool, running: Bool) -> TranscriptNotice? {
        switch state {
        case nil: return nil
        case .loading: return isEmpty && !running ? .loading : nil
        case .failed: return isEmpty && !running ? .failedEmpty : .failedLine
        }
    }
}
