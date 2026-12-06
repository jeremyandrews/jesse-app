import XCTest
import AppKit
import SwiftUI
import JesseNetworking
import JesseVault
@testable import Jesse_Mac

/// Before and after screenshots of the Mac screens whose wording UW1 changed, rendered off
/// screen: an `NSHostingView` in a window placed off every display, drawn with
/// `cacheDisplay(in:to:)`, as `MacWorkScreenshotTests` does. Nothing is captured from the
/// screen, the pointer is never moved, and no permission is asked for.
///
/// Skipped unless the run asks for it: `TEST_RUNNER_UW1_BRIDGE=host,port,token` and
/// `TEST_RUNNER_UW1_SHOTS_DIR=<dir>` on the `xcodebuild test` line, pointed at a scratch
/// bridge. The connection is entered as Settings › Manual would store it, in an in-memory
/// Keychain, so no real Keychain item is read or written.
@MainActor
final class MacWordingScreenshotTests: XCTestCase {

    private enum SetupError: Error, CustomStringConvertible {
        case malformed(String)
        var description: String { switch self { case .malformed(let why): return why } }
    }

    private var windows: [NSWindow] = []
    private var config: JesseConfig!

    override func setUp() async throws {
        try await super.setUp()
        guard let raw = ProcessInfo.processInfo.environment["UW1_BRIDGE"] else {
            throw XCTSkip("screenshots are taken only with UW1_BRIDGE set")
        }
        let parts = raw.split(separator: ",", omittingEmptySubsequences: false)
            .map { $0.trimmingCharacters(in: .whitespaces) }
        guard parts.count == 3, !parts[0].isEmpty, !parts[2].isEmpty,
              let port = Int(parts[1]), (1...65_535).contains(port) else {
            throw SetupError.malformed("UW1_BRIDGE must be host,port,token with a port from 1 to 65535")
        }
        config = JesseConfig(host: parts[0], port: port, token: parts[2])
        // Settings also shows the owner name and the vault folder, which it reads from this
        // process's own preferences rather than from the store built below. On a host where
        // either is set, the picture would carry a real value, so refuse instead.
        if OfflineLookupSettings().ownerName != nil || VaultFolder().hasBookmark {
            throw SetupError.malformed("this host has an owner name or a vault folder set, which Settings would show; run on a host without them")
        }
    }

    override func tearDown() async throws {
        for window in windows {
            window.contentView = nil
            window.close()
        }
        windows = []
        try await super.tearDown()
    }

    private var shotsDir: URL {
        get throws {
            let path = try XCTUnwrap(ProcessInfo.processInfo.environment["UW1_SHOTS_DIR"])
            let dir = URL(fileURLWithPath: path, isDirectory: true)
            try FileManager.default.createDirectory(at: dir, withIntermediateDirectories: true)
            return dir
        }
    }

    private func write(_ host: NSView, _ name: String) throws {
        host.display()
        let rep = try XCTUnwrap(host.bitmapImageRepForCachingDisplay(in: host.bounds))
        host.cacheDisplay(in: host.bounds, to: rep)
        let png = try XCTUnwrap(rep.representation(using: .png, properties: [:]))
        try png.write(to: try shotsDir.appendingPathComponent(name))
    }

    /// `settle` is how many 50 ms layout passes to allow before drawing: Settings loads its
    /// model list from the bridge, a fixed caption needs only a couple.
    private func host<V: View>(_ view: V, width: CGFloat, height: CGFloat,
                               settle: Int = 80) async throws -> NSView {
        let host = NSHostingView(rootView: view
            .frame(width: width, height: height, alignment: .topLeading)
            .background(Color(nsColor: .windowBackgroundColor)))
        let window = makeTestWindow(contentRect: NSRect(x: -20_000, y: -20_000, width: width,
                                                        height: height),
                                    styleMask: [.titled], backing: .buffered, defer: false)
        window.contentView = host
        windows.append(window)
        for _ in 0..<settle {
            try await Task.sleep(for: .milliseconds(50))
            host.layoutSubtreeIfNeeded()
        }
        return host
    }

    private func scrollViews(in view: NSView) -> [NSScrollView] {
        var found: [NSScrollView] = []
        if let scroll = view as? NSScrollView { found.append(scroll) }
        for sub in view.subviews { found += scrollViews(in: sub) }
        return found
    }

    /// Settings as the window draws it, then page by page down the form.
    func testUW1MacSettings() async throws {
        let keychain = FakeKeychain()
        let store = MacConfigStore(store: keychain.configStore(service: "uw1.screenshots"),
                                   defaults: UserDefaults(suiteName: "uw1.screenshots")!,
                                   legacyCopy: { _, _ in errSecItemNotFound },
                                   legacyDelete: { _ in errSecSuccess })
        store.save(host: config.host, port: config.port, token: config.token)
        let view = try await host(MacSettingsView(configStore: store), width: 480, height: 520)
        // The model list loads from the bridge on appear.
        for _ in 0..<60 {
            try await Task.sleep(for: .milliseconds(50))
            view.layoutSubtreeIfNeeded()
        }
        try write(view, "mac-settings-page-01.png")
        guard let scroll = scrollViews(in: view)
            .max(by: { ($0.documentView?.frame.height ?? 0) < ($1.documentView?.frame.height ?? 0) }),
              let document = scroll.documentView else { return }
        let visible = scroll.contentView.bounds.height
        let total = document.frame.height
        var y = visible - 40
        var page = 2
        while y < total - 1 && page < 20 {
            let target = min(y, total - visible)
            scroll.contentView.scroll(to: NSPoint(x: 0, y: document.isFlipped ? target : total - visible - target))
            scroll.reflectScrolledClipView(scroll.contentView)
            for _ in 0..<10 {
                try await Task.sleep(for: .milliseconds(50))
                view.layoutSubtreeIfNeeded()
            }
            try write(view, String(format: "mac-settings-page-%02d.png", page))
            if target >= total - visible { break }
            y += visible - 40
            page += 1
        }
    }

    /// The notice above the composer when the bridge cannot be reached.
    func testUW1MacCaptureNotice() async throws {
        let view = try await host(MacCaptureOfferNotice().padding(12), width: 620, height: 64,
                                  settle: 2)
        try write(view, "mac-capture-notice.png")
    }
}
