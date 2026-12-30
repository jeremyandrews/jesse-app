import CoreData
import Foundation
import SwiftData

/// The bridge's sync token as of the last list answer this device applied AND saved, kept beside
/// the identity of the store it was saved into.
///
/// A token says "I hold everything up to here", which is true of one store only. If the store is
/// replaced (it could not be opened and this launch runs on an empty one, or it was wiped), the
/// token would hide every chat that did not change since, so it is not used for any other.
///
/// In `UserDefaults`, not the model store: it is sync state, not conversation data.
public struct ConversationSyncStore {
    private static let key = "jesse.conversations.sync"
    private let defaults: UserDefaults

    public init(defaults: UserDefaults = .standard) { self.defaults = defaults }

    private var saved: [String: String]? { defaults.dictionary(forKey: Self.key) as? [String: String] }

    /// The token to ask for changes with, or nil when this store needs the whole list.
    public func token(for store: String?) -> String? {
        guard let store, let saved, saved["store"] == store else { return nil }
        return saved["token"]
    }

    /// Whether a token is held for some other store. What else is remembered about the list, its
    /// ETag, is then about that store as well.
    public func isForeign(to store: String?) -> Bool {
        guard let saved else { return false }
        return saved["store"] != store
    }

    /// Call only once everything the token covers is saved. A store that cannot be told apart
    /// from another gets no token: it reads the whole list each time.
    public func setToken(_ token: String?, for store: String?) {
        guard let token, let store else { return defaults.removeObject(forKey: Self.key) }
        defaults.set(["store": store, "token": token], forKey: Self.key)
    }
}

/// Which store a container has open: the id SQLite carries for the file's whole life, or one of
/// its own for a store in memory.
@MainActor
public enum LocalStoreIdentity {
    private static let launch = UUID().uuidString
    private static var known: [ObjectIdentifier: (container: Weak, id: String)] = [:]
    private struct Weak { weak var container: ModelContainer? }

    public static func of(_ container: ModelContainer) -> String? {
        let key = ObjectIdentifier(container)
        if let hit = known[key], hit.container.container === container { return hit.id }
        guard let configuration = container.configurations.first else { return nil }
        let id: String
        if configuration.isStoredInMemoryOnly {
            id = "memory-\(launch)-\(UUID().uuidString)"
        } else {
            guard let metadata = try? NSPersistentStoreCoordinator.metadataForPersistentStore(
                      type: .sqlite, at: configuration.url),
                  let uuid = metadata[NSStoreUUIDKey] as? String else { return nil }
            id = uuid
        }
        known = known.filter { $0.value.container.container != nil }
        known[key] = (Weak(container: container), id)
        return id
    }
}
