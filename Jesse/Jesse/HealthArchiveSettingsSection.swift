import SwiftUI

/// The Settings row for the health archive: where the copy to the Studio's archive stands,
/// and the button that runs the first backfill in the foreground. There is no toggle: the
/// archive is on whenever Apple Health is connected and the bridge answers.
struct HealthArchiveSettingsSection: View {
    /// The run reads Health only while the phone is unlocked and stops when it locks, so the
    /// instruction covers the whole first backfill, not just its start.
    static let footer =
        "Copies your Apple Health data, workouts and routes to Jesse's archive. Keep this iPhone unlocked and charging, with Jesse open, until the first backfill finishes."

    @State private var archive = HealthArchiveSync.shared

    var body: some View {
        Section {
            LabeledContent("Health archive", value: stateText)
            if let last = archive.lastSync {
                LabeledContent("Last sync") {
                    Text(last, format: .relative(presentation: .named))
                }
            }
            if let error = archive.lastError {
                LabeledContent("Last error", value: error)
            }
            Button {
                Task { await archive.startBackfill() }
            } label: {
                if archive.isRunning {
                    HStack { ProgressView(); Text("Syncing…") }
                } else {
                    Label("Start backfill", systemImage: "arrow.up.doc")
                }
            }
            .disabled(archive.isRunning || archive.state == .off)
        } footer: {
            Text(Self.footer)
        }
    }

    private var stateText: String {
        switch archive.state {
        case .off: return "Off"
        case .notConfigured: return "Not set up on the bridge"
        case .upToDate: return "Up to date"
        case .backfilling(let sent, let done, let total):
            return archive.isRunning
                ? "Backfilling: \(sent) sent, \(done) of \(total) types done"
                : "Backfill incomplete: \(done) of \(total) types done"
        }
    }
}
