import AppKit
import SwiftUI
import ServiceManagement

@main
struct FlashMapApp: App {
    @StateObject private var model = FlashMapModel()

    init() {
        if let iconURL = Bundle.main.url(forResource: "FlashMapIcon", withExtension: "png"),
           let icon = NSImage(contentsOf: iconURL) {
            NSApplication.shared.applicationIconImage = icon
        }
    }

    var body: some Scene {
        MenuBarExtra {
            VStack(alignment: .leading, spacing: 12) {
                Label("FlashMap", systemImage: "bolt.fill")
                    .font(.headline)

                Button {
                    model.chooseRepository()
                } label: {
                    Label("Choose Repository…", systemImage: "folder")
                }
                Text(model.repositoryURL.path)
                    .font(.caption2)
                    .foregroundStyle(.secondary)
                    .lineLimit(2)
                    .truncationMode(.middle)
                    .textSelection(.enabled)
                Text("Changes apply immediately; an active daemon restarts automatically.")
                    .font(.caption2)
                    .foregroundStyle(.secondary)

                if let error = model.lastError {
                    Text(error)
                        .font(.caption)
                        .foregroundStyle(.red)
                        .fixedSize(horizontal: false, vertical: true)
                }

                HStack {
                    MetricView(title: "Agent calls", value: "\(model.activeAgentCalls)")
                    MetricView(title: "Tokens saved", value: model.formattedTokens)
                    MetricView(title: "Status", value: model.status)
                }

                Divider()

                Button(model.status == "Connected" ? "Restart Daemon" : "Start FlashMap") {
                    model.startDaemon()
                }

                if model.status == "Connected" {
                    Button("Stop Daemon") {
                        model.stopDaemon()
                    }
                }

                Toggle("Open at Login", isOn: Binding(
                    get: { model.openAtLogin },
                    set: { model.setOpenAtLogin($0) }
                ))

                Divider()

                Toggle("VS Code", isOn: $model.vsCodeEnabled)
                Toggle("Claude", isOn: $model.claudeEnabled)
                Toggle("Cursor", isOn: $model.cursorEnabled)
                Toggle("Codex", isOn: $model.codexEnabled)
                Toggle("Zed", isOn: $model.zedEnabled)

                Divider()

                Button("Quit FlashMap") {
                    NSApplication.shared.terminate(nil)
                }
                .keyboardShortcut("q")
            }
            .padding()
            .frame(width: 310)
        } label: {
            Image(nsImage: FlashMapLogo.menuBarImage())
        }
    }
}

private struct MetricView: View {
    let title: String
    let value: String

    var body: some View {
        VStack(alignment: .leading, spacing: 3) {
            Text(title)
                .font(.caption)
                .foregroundStyle(.secondary)
            Text(value)
                .font(.headline)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}
