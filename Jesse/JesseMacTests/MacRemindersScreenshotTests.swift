import XCTest
import AppKit
import SwiftUI
import JesseNetworking
import JesseTodayDisplay
@testable import Jesse_Mac

/// The Reminders surface (RM4) as the Mac draws it, against a scratch bridge serving a seeded
/// reminders store, rendered off screen: an `NSHostingView` in a window placed off every
/// display, drawn with `cacheDisplay(in:to:)`, as `MacWorkScreenshotTests` does. Nothing is
/// captured from the screen, the pointer is never moved, and no permission is asked for. The
/// test presses nothing.
///
/// Skipped unless the run asks for it: `TEST_RUNNER_RM4_BRIDGE=host,port,token` and
/// `TEST_RUNNER_RM4_SHOTS_DIR=<dir>` on the `xcodebuild test` line, pointed at a scratch
/// bridge, never the live one.
@MainActor
final class MacRemindersScreenshotTests: XCTestCase {

    private var windows: [NSWindow] = []
    private var config: JesseConfig!
    private var savedSegment: Any?

    override func setUp() async throws {
        try await super.setUp()
        guard let raw = ProcessInfo.processInfo.environment["RM4_BRIDGE"] else {
            throw XCTSkip("screenshots are taken only with RM4_BRIDGE set")
        }
        let parts = raw.split(separator: ",").map(String.init)
        guard parts.count == 3, let port = Int(parts[1]) else {
            XCTFail("RM4_BRIDGE must be host,port,token")
            return
        }
        config = JesseConfig(host: parts[0], port: port, token: parts[2])
        // The day segment, put back afterwards: it is this Mac's own remembered choice.
        savedSegment = UserDefaults.standard.object(forKey: TodayViewPreferences.segmentKey)
        UserDefaults.standard.set(TodaySegment.today.rawValue, forKey: TodayViewPreferences.segmentKey)
    }

    override func tearDown() async throws {
        for window in windows {
            window.contentView = nil
            window.close()
        }
        windows = []
        if config != nil {
            if let savedSegment {
                UserDefaults.standard.set(savedSegment, forKey: TodayViewPreferences.segmentKey)
            } else {
                UserDefaults.standard.removeObject(forKey: TodayViewPreferences.segmentKey)
            }
        }
        try await super.tearDown()
    }

    @discardableResult
    private func render<V: View>(_ view: V, _ name: String, width: CGFloat = 900,
                                 height: CGFloat) async throws -> NSView {
        let host = NSHostingView(rootView: view
            .frame(width: width, height: height, alignment: .topLeading)
            .background(Color(nsColor: .windowBackgroundColor)))
        let window = makeTestWindow(contentRect: NSRect(x: -20_000, y: -20_000, width: width,
                                                        height: height),
                                    styleMask: [.titled], backing: .buffered, defer: false)
        window.contentView = host
        windows.append(window)
        for _ in 0..<60 {
            try await Task.sleep(for: .milliseconds(50))
            host.layoutSubtreeIfNeeded()
        }
        let path = try XCTUnwrap(ProcessInfo.processInfo.environment["RM4_SHOTS_DIR"])
        let dir = URL(fileURLWithPath: path, isDirectory: true)
        try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
        host.display()
        let rep = try XCTUnwrap(host.bitmapImageRepForCachingDisplay(in: host.bounds))
        host.cacheDisplay(in: host.bounds, to: rep)
        let png = try XCTUnwrap(rep.representation(using: .png, properties: [:]))
        try png.write(to: dir.appendingPathComponent(name))
        return host
    }

    /// The titles of every pop-up menu under `view`: the Snooze buttons' choices, read from
    /// the menus AppKit built for them (an open menu cannot be drawn off screen).
    private func menuTitles(in view: NSView) -> [[String]] {
        var found: [[String]] = []
        if let menu = view.menu, !menu.items.isEmpty { found.append(menu.items.map(\.title)) }
        if let popup = view as? NSPopUpButton { found.append(popup.itemTitles) }
        for sub in view.subviews { found += menuTitles(in: sub) }
        return found
    }

    func testRM4MacShots() async throws {
        let make: @MainActor () -> JesseBridgeClient = { [config] in
            JesseBridgeClient(config: config!)
        }
        let reminders = RemindersModel(client: { make() }, undelivered: .retryOnce())
        await reminders.load()
        XCTAssertGreaterThanOrEqual(reminders.needsAttention.count, 3)
        XCTAssertGreaterThanOrEqual(reminders.upcoming.count, 2)
        XCTAssertGreaterThanOrEqual(reminders.recent.count, 2)

        let day = TodayDashboardModel(makeClient: make)
        try await render(NavigationStack {
            TodayListView(model: day, reminders: reminders)
        }, "rm4-mac-1-today-needs-attention.png", height: 760)
        try await render(NavigationStack {
            TodayListView(model: day, reminders: reminders)
        }, "rm4-mac-4-today-full-page.png", height: 1_300)

        let list = try await render(RemindersScreen(model: reminders),
                                    "rm4-mac-2-all-reminders.png", width: 620, height: 620)
        print("RM4-MAC-MENUS \(menuTitles(in: list))")
        try await render(RemindersScreen(model: reminders),
                         "rm4-mac-3-all-reminders-full-page.png", width: 620, height: 1_000)
    }
}
