import Foundation

/// One page of `GET /jesse/conversations`.
public struct ConversationsPage: Sendable, Equatable {
    public let conversations: [ConversationSummary]
    /// Every page carries all the deletion tombstones, not only its own share.
    public let deleted: [ConversationTombstone]
    /// The tag of the WHOLE list, on a pull's first page only. Never one page's own tag, which
    /// would not move for a star or a title further down.
    public let etag: String?
    /// How many conversations the list held when this page was cut; nil from a bridge that
    /// predates paging, which answers with everything.
    public let total: Int?
    public let hasMore: Bool

    public init(conversations: [ConversationSummary], deleted: [ConversationTombstone],
                etag: String?, total: Int? = nil, hasMore: Bool = false) {
        self.conversations = conversations
        self.deleted = deleted
        self.etag = etag
        self.total = total
        self.hasMore = hasMore
    }
}

public enum FirstConversationsPage: Sendable, Equatable {
    case notModified
    case page(ConversationsPage)
}

/// Where one paged pull of the conversation list has got to.
///
/// The bridge cuts every page from the list as it is at that moment, so a chat can move between
/// two calls: a reply lifts one from further down to the top, already read, and a deletion
/// slides one up across the edge of a page already read. Either way the pull has then seen fewer
/// chats than the list holds, which is how it knows to read from the top again.
///
/// A chat it did see can also have changed since. That needs nothing here: `etag` is from before
/// the first page, so it no longer matches and the next pull reads the list again.
public struct ConversationPull: Sendable {
    public static let firstPage = 50
    /// Larger than the first: every page counts against the bridge's rate limit (30 calls a
    /// minute by default), which sending a message shares.
    public static let laterPage = 500
    /// How often the list is read from the top before a pull gives up on catching it still.
    public static let maxSweeps = 3

    public private(set) var offset = 0
    public private(set) var etag: String?
    public private(set) var isFinished = false
    /// Whether every chat was seen. Only then is the pull a success, and may `etag` be stored.
    public private(set) var isComplete = false

    /// The chats seen, less those deleted since the pull began.
    private var seen: Set<String> = []
    /// The tombstones the first page carried. A chat listed in spite of one is there, so only a
    /// later tombstone takes a chat off the count.
    private var oldTombstones: Set<String>?
    private var sweep = 1

    public init() {}

    /// Whether the next page is the pull's very first, the one an unchanged list answers for.
    public var isAtStart: Bool { sweep == 1 && offset == 0 }
    public var limit: Int { offset == 0 ? Self.firstPage : Self.laterPage }

    /// Account for a page that has been applied and saved.
    public mutating func take(_ page: ConversationsPage) {
        if isAtStart { etag = page.etag }
        let deleted = Set(page.deleted.map(\.conversationId))
        seen.formUnion(page.conversations.map(\.conversationId))
        seen.subtract(deleted.subtracting(oldTombstones ?? deleted))
        oldTombstones = oldTombstones ?? deleted
        let sawAll = page.total.map { seen.count >= $0 } ?? true
        offset += page.conversations.count

        let atEnd = !page.hasMore || page.conversations.isEmpty
        if sawAll && (atEnd || sweep > 1) {
            isFinished = true
            isComplete = true
        } else if atEnd {
            if sweep == Self.maxSweeps { isFinished = true }
            sweep += 1
            offset = 0
        }
    }
}
