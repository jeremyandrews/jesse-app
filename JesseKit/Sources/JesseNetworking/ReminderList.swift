import Foundation

// The app's Reminders list: what `GET /jesse/reminders` serves, and the calls a row's buttons
// make. The bridge owns every reminder (agents create them through the reminders MCP server);
// the app only lists them, answers one (Done, Snooze, Cancel) and keeps notes on one. Nothing
// here creates or edits a reminder's text or time.

/// One reminder as `GET /jesse/reminders` serves it. Every field the app does not need is
/// left out, and every one it does is optional on the wire except `id`, `text` and `state`,
/// so an older bridge (one without `group` / `needs_attention`) still decodes: see
/// `ReminderListItem.group`.
public nonisolated struct ReminderListItem: Decodable, Equatable, Sendable, Identifiable {
    public let id: String
    public let text: String
    /// `active`, `fired` (a one-off that fired and nobody answered), `done`, `cancelled` or
    /// `missed`.
    public let state: String
    /// `HH:MM` in the reminder's zone.
    public let localTime: String?
    /// The IANA zone the reminder's wall clock is read in.
    public let zone: String?
    /// How it repeats, `nil` for a one-off: `{"kind": "weekly", "days": ["mon"]}`.
    public let recurrence: ReminderRecurrence?
    public let nextFireUTC: Date?
    public let snoozedUntilUTC: Date?
    public let lastFiredAt: Date?
    public let closedAt: Date?
    public let firedCount: Int
    /// The bridge's own answer to "is this waiting for the owner", from bridge 0.248.0 on.
    public let needsAttention: Bool?
    /// `attention`, `upcoming` or `recent`, from bridge 0.248.0 on.
    private let wireGroup: String?
    /// The notes, oldest first, from bridge 0.249.0 on; empty from an older one.
    public let notes: [ReminderNote]
    /// How many notes it has: the bridge's `note_count`, else the notes it sent.
    public let noteCount: Int

    enum CodingKeys: String, CodingKey {
        case id, text, state, zone, recurrence
        case localTime = "local_time"
        case nextFireUTC = "next_fire_utc"
        case snoozedUntilUTC = "snoozed_until_utc"
        case lastFiredAt = "last_fired_at"
        case closedAt = "closed_at"
        case firedCount = "fired_count"
        case needsAttention = "needs_attention"
        case wireGroup = "group"
        case notes
        case noteCount = "note_count"
    }

    public init(id: String, text: String, state: String, localTime: String? = nil,
                zone: String? = nil, recurrence: ReminderRecurrence? = nil,
                nextFireUTC: Date? = nil, snoozedUntilUTC: Date? = nil,
                lastFiredAt: Date? = nil, closedAt: Date? = nil, firedCount: Int = 0,
                needsAttention: Bool? = nil, group: ReminderGroup? = nil,
                notes: [ReminderNote] = []) {
        self.id = id
        self.text = text
        self.state = state
        self.localTime = localTime
        self.zone = zone
        self.recurrence = recurrence
        self.nextFireUTC = nextFireUTC
        self.snoozedUntilUTC = snoozedUntilUTC
        self.lastFiredAt = lastFiredAt
        self.closedAt = closedAt
        self.firedCount = firedCount
        self.needsAttention = needsAttention
        self.wireGroup = group?.rawValue
        self.notes = notes
        self.noteCount = notes.count
    }

    public init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        text = try c.decode(String.self, forKey: .text)
        state = try c.decode(String.self, forKey: .state)
        localTime = try c.decodeIfPresent(String.self, forKey: .localTime)
        zone = try c.decodeIfPresent(String.self, forKey: .zone)
        recurrence = try? c.decodeIfPresent(ReminderRecurrence.self, forKey: .recurrence)
        nextFireUTC = Self.date(c, .nextFireUTC)
        snoozedUntilUTC = Self.date(c, .snoozedUntilUTC)
        lastFiredAt = Self.date(c, .lastFiredAt)
        closedAt = Self.date(c, .closedAt)
        firedCount = (try? c.decodeIfPresent(Int.self, forKey: .firedCount)) ?? 0
        needsAttention = try? c.decodeIfPresent(Bool.self, forKey: .needsAttention)
        wireGroup = try? c.decodeIfPresent(String.self, forKey: .wireGroup)
        notes = ((try? c.decodeIfPresent([ReminderNote].self, forKey: .notes)) ?? nil) ?? []
        noteCount = ((try? c.decodeIfPresent(Int.self, forKey: .noteCount)) ?? nil) ?? notes.count
    }

    private static func date(_ c: KeyedDecodingContainer<CodingKeys>, _ key: CodingKeys) -> Date? {
        guard let raw = try? c.decodeIfPresent(String.self, forKey: key) else { return nil }
        return ReminderListItem.parseUTC(raw)
    }

    /// The bridge writes `2026-12-08T09:00:00Z`.
    static func parseUTC(_ raw: String) -> Date? {
        ReminderWireTime.parse(raw)
    }

    /// Which part of the list it is drawn in. The bridge's `group` when it sends one; for an
    /// older bridge, the same rule read from the fields it always sent: a `fired` one-off
    /// needs attention, an `active` one is upcoming, anything else is recent.
    public var group: ReminderGroup {
        if let wireGroup, let g = ReminderGroup(rawValue: wireGroup) { return g }
        if needsAttention == true || state == "fired" { return .attention }
        if state == "active" { return .upcoming }
        return .recent
    }

    /// The reminder's own zone, for "tomorrow 09:00"; the device's when it names none.
    public var timeZone: TimeZone {
        zone.flatMap(TimeZone.init(identifier:)) ?? .current
    }

    /// Cancel applies to one that can still fire: anything active (a waiting series too).
    public var canCancel: Bool { state == "active" }

    /// Done applies to one waiting for the owner, and finishes an upcoming one-off early. On
    /// an upcoming series it would do nothing visible, so it is not offered there.
    public var canMarkDone: Bool {
        group == .attention || (group == .upcoming && recurrence == nil)
    }

    /// Snooze applies to one that fired and is waiting. Before a reminder fires there is
    /// nothing to put off.
    public var canSnooze: Bool { group == .attention }
}

/// Where a reminder sits in the app's list.
public nonisolated enum ReminderGroup: String, Sendable, Equatable, CaseIterable {
    /// Fired, and nobody has pressed Done.
    case attention
    /// Still to fire (including a snoozed one).
    case upcoming
    /// Done, cancelled or missed.
    case recent
}

/// A reminder's repeat rule, as the bridge writes it.
public nonisolated struct ReminderRecurrence: Decodable, Equatable, Sendable {
    public let kind: String
    public let days: [String]?
    public let day: Int?
    public let n: Int?
    public let until: String?
    public let count: Int?

    public init(kind: String, days: [String]? = nil, day: Int? = nil, n: Int? = nil,
                until: String? = nil, count: Int? = nil) {
        self.kind = kind
        self.days = days
        self.day = day
        self.n = n
        self.until = until
        self.count = count
    }

    /// "Every day", "Weekdays", "Mon, Thu", "Monthly on the 31st", "Every 3 days".
    public var summary: String {
        switch kind {
        case "daily": return "Every day"
        case "weekdays": return "Weekdays"
        case "weekly":
            let names = (days ?? []).map { $0.prefix(1).uppercased() + $0.dropFirst() }
            return names.isEmpty ? "Weekly" : "Every " + names.joined(separator: ", ")
        case "monthly": return day.map { "Monthly on day \($0)" } ?? "Monthly"
        case "every_n_days": return n.map { "Every \($0) days" } ?? "Repeating"
        default: return "Repeating"
        }
    }
}

/// One note on a reminder, as `GET /jesse/reminders` serves it.
public nonisolated struct ReminderNote: Decodable, Equatable, Sendable, Identifiable {
    public let id: String
    public let text: String
    /// `user` (the owner, from the app) or `agent` (Jesse, through `add_reminder_note`).
    public let author: String
    public let at: Date?
    /// The key the app sent the note with, when it came from the app: how a note written
    /// here is recognised once the bridge has it.
    public let clientKey: String?

    public init(id: String, text: String, author: String, at: Date?, clientKey: String? = nil) {
        self.id = id
        self.text = text
        self.author = author
        self.at = at
        self.clientKey = clientKey
    }

    enum CodingKeys: String, CodingKey { case id, text, author, at, clientKey = "client_key" }

    public init(from decoder: any Decoder) throws {
        let c = try decoder.container(keyedBy: CodingKeys.self)
        id = try c.decode(String.self, forKey: .id)
        text = try c.decode(String.self, forKey: .text)
        author = (try? c.decodeIfPresent(String.self, forKey: .author)) ?? "user"
        at = ((try? c.decodeIfPresent(String.self, forKey: .at)) ?? nil).flatMap(ReminderWireTime.parse)
        clientKey = (try? c.decodeIfPresent(String.self, forKey: .clientKey)) ?? nil
    }

    /// Whether the owner wrote it, and so may delete it from the app.
    public var isByUser: Bool { author == "user" }
}

/// The bridge's UTC stamps, `2026-12-08T09:00:00Z`, parsed with one shared formatter.
nonisolated enum ReminderWireTime {
    nonisolated(unsafe) private static let formatter: ISO8601DateFormatter = {
        let f = ISO8601DateFormatter()
        f.formatOptions = [.withInternetDateTime]
        return f
    }()
    private static let lock = NSLock()

    static func parse(_ raw: String) -> Date? {
        lock.lock()
        defer { lock.unlock() }
        return formatter.date(from: raw)
    }
}

/// `GET /jesse/reminders`'s body.
struct ReminderListBody: Decodable {
    let reminders: [ReminderListItem]
}

/// The list call the Reminders screen makes beside the actions every reminder caller has. A
/// seam so the list's model can be driven by a fake; `JesseBridgeClient` is the one real
/// conformer, and the call itself lives beside the other reminder calls in
/// `JesseBridgeClient.swift`.
public protocol ReminderManaging: ReminderActing {
    func listReminders() async throws -> [ReminderListItem]
}

extension JesseBridgeClient: ReminderManaging {}
