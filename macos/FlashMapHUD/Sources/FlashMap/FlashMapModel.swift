import Foundation
import Darwin
import ServiceManagement
import AppKit

@MainActor
final class FlashMapModel: ObservableObject {
    @Published var activeAgentCalls = 0
    @Published var tokensSaved = 0
    @Published var status = "Connecting"
    @Published var openAtLogin = false
    @Published private(set) var repositoryURL: URL
    @Published var lastError: String?
    private var daemonProcess: Process?
    private var restartDaemonAfterExit = false
    @Published var vsCodeEnabled = true {
        didSet { UserDefaults.standard.set(vsCodeEnabled, forKey: "flashmap.vscode") }
    }
    @Published var claudeEnabled = true {
        didSet { UserDefaults.standard.set(claudeEnabled, forKey: "flashmap.claude") }
    }
    @Published var cursorEnabled = true {
        didSet { UserDefaults.standard.set(cursorEnabled, forKey: "flashmap.cursor") }
    }
    @Published var codexEnabled = true {
        didSet { UserDefaults.standard.set(codexEnabled, forKey: "flashmap.codex") }
    }
    @Published var zedEnabled = true {
        didSet { UserDefaults.standard.set(zedEnabled, forKey: "flashmap.zed") }
    }

    private var timer: Timer?

    var formattedTokens: String {
        if tokensSaved >= 1_000_000 {
            return String(format: "%.1fM", Double(tokensSaved) / 1_000_000)
        }
        if tokensSaved >= 1_000 {
            return String(format: "%.1fK", Double(tokensSaved) / 1_000)
        }
        return "\(tokensSaved)"
    }

    init() {
        let defaults = UserDefaults.standard
        let savedPath = defaults.string(forKey: "flashmap.repositoryPath")
        let savedURL = savedPath.map { URL(fileURLWithPath: $0, isDirectory: true) }
        repositoryURL = savedURL ?? FileManager.default.homeDirectoryForCurrentUser
        loadAgentState()
        refreshOpenAtLogin()
        timer = Timer.scheduledTimer(withTimeInterval: 1.0, repeats: true) { [weak self] _ in
            Task { @MainActor in
                self?.refreshTelemetry()
            }
        }
        refreshTelemetry()
    }

    func refreshTelemetry() {
        guard let data = readDaemonHTTP() else {
            status = "Offline"
            activeAgentCalls = 0
            return
        }
        guard let object = try? JSONSerialization.jsonObject(with: data) as? [String: Any] else {
            status = "Invalid"
            return
        }
        status = "Connected"
        activeAgentCalls = object["active_agent_calls"] as? Int ?? 0
        tokensSaved = object["tokens_saved"] as? Int ?? 0
    }

    func startDaemon() {
        var isDirectory: ObjCBool = false
        guard FileManager.default.fileExists(
            atPath: repositoryURL.path,
            isDirectory: &isDirectory
        ), isDirectory.boolValue else {
            lastError = "Choose an existing repository folder."
            status = "Offline"
            return
        }

        if let process = daemonProcess, process.isRunning {
            restartDaemonAfterExit = true
            lastError = nil
            status = "Restarting"
            process.terminationHandler = { [weak self] _ in
                Task { @MainActor in
                    guard let self, self.restartDaemonAfterExit else {
                        return
                    }
                    self.restartDaemonAfterExit = false
                    self.daemonProcess = nil
                    self.launchDaemon()
                }
            }
            process.terminate()
            return
        }

        launchDaemon()
    }

    private func launchDaemon() {
        let process = Process()
        let bundledExecutable = Bundle.main.bundleURL
            .appendingPathComponent("Contents/MacOS/FlashMapCLI")
        process.executableURL = FileManager.default.isExecutableFile(atPath: bundledExecutable.path)
            ? bundledExecutable
            : URL(fileURLWithPath: "/usr/local/bin/flashmap")
        process.arguments = ["daemon", "--port", "7432"]
        process.currentDirectoryURL = repositoryURL
        process.standardOutput = FileHandle.nullDevice
        process.standardError = FileHandle.nullDevice
        do {
            try process.run()
            daemonProcess = process
            lastError = nil
            status = "Starting"
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.5) { [weak self] in
                self?.refreshTelemetry()
            }
        } catch {
            lastError = "Could not start FlashMap: \(error.localizedDescription)"
            status = "Offline"
        }
    }

    func chooseRepository() {
        let shouldRestartDaemon = daemonProcess?.isRunning == true
        let panel = NSOpenPanel()
        panel.title = "Choose FlashMap Repository"
        panel.message = "Select the repository folder FlashMap should index."
        panel.prompt = "Choose Repository"
        panel.canChooseFiles = false
        panel.canChooseDirectories = true
        panel.allowsMultipleSelection = false
        panel.directoryURL = repositoryURL

        guard panel.runModal() == .OK, let url = panel.url else {
            return
        }
        repositoryURL = url.standardizedFileURL
        UserDefaults.standard.set(repositoryURL.path, forKey: "flashmap.repositoryPath")
        lastError = nil
        if shouldRestartDaemon {
            startDaemon()
        }
    }

    func stopDaemon() {
        restartDaemonAfterExit = false
        daemonProcess?.terminationHandler = nil
        daemonProcess?.terminate()
        daemonProcess = nil
        status = "Offline"
    }

    func setOpenAtLogin(_ enabled: Bool) {
        do {
            if enabled {
                try SMAppService.mainApp.register()
            } else {
                try SMAppService.mainApp.unregister()
            }
            openAtLogin = SMAppService.mainApp.status == .enabled
        } catch {
            openAtLogin = false
        }
    }

    private func refreshOpenAtLogin() {
        openAtLogin = SMAppService.mainApp.status == .enabled
    }

    private func loadAgentState() {
        let defaults = UserDefaults.standard
        vsCodeEnabled = defaults.object(forKey: "flashmap.vscode") as? Bool ?? true
        claudeEnabled = defaults.object(forKey: "flashmap.claude") as? Bool ?? true
        cursorEnabled = defaults.object(forKey: "flashmap.cursor") as? Bool ?? true
        codexEnabled = defaults.object(forKey: "flashmap.codex") as? Bool ?? true
        zedEnabled = defaults.object(forKey: "flashmap.zed") as? Bool ?? true
    }

    private func readDaemonHTTP() -> Data? {
        guard let url = URL(string: "http://127.0.0.1:7432/mcp") else {
            return nil
        }
        var request = URLRequest(url: url)
        request.httpMethod = "POST"
        request.setValue("application/json", forHTTPHeaderField: "Content-Type")
        request.httpBody = try? JSONSerialization.data(withJSONObject: [
            "jsonrpc": "2.0",
            "id": 1,
            "method": "ping",
            "params": [:]
        ])

        let semaphore = DispatchSemaphore(value: 0)
        var result: Data?
        let task = URLSession.shared.dataTask(with: request) { data, response, _ in
            if let httpResponse = response as? HTTPURLResponse,
               httpResponse.statusCode == 200 {
                result = data
            }
            semaphore.signal()
        }
        task.resume()
        _ = semaphore.wait(timeout: .now() + 0.75)
        return result
    }
}
