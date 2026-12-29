import Foundation

/// The UI-test seam for a phone that holds no chats yet, and nothing else.
///
/// `JESSE_UITEST_EMPTY_STORE=1` arms it. The app then opens a store file of its own, new at
/// every launch, so a test can watch the Chats list fill from a stub bridge (see
/// `SlowLinkUITests`) without the ordinary store. Compiled out of Release, on the same terms as
/// `JESSE_UITEST_BRIDGE`.
///
/// `JESSE_UITEST_TAP=<conversation id>` with it posts the tap of a notification for a chat this
/// empty phone has never held.
@MainActor
enum EmptyStoreUITestSeam {
    /// Nil, for the ordinary store, when unarmed. The temporary directory is the system's to
    /// clear, so nothing here deletes a store.
    nonisolated static let storeURL: URL? = {
        #if DEBUG
        guard ProcessInfo.processInfo.environment["JESSE_UITEST_EMPTY_STORE"] != nil else { return nil }
        return URL.temporaryDirectory.appendingPathComponent("empty-\(UUID().uuidString).store")
        #else
        return nil
        #endif
    }()

    /// Post the tap, if one was asked for.
    static func arm() {
        #if DEBUG
        guard storeURL != nil,
              let cid = ProcessInfo.processInfo.environment["JESSE_UITEST_TAP"] else { return }
        PushRouter.shared.pendingTap = PushTap(jobId: nil, conversationId: cid)
        #endif
    }
}
