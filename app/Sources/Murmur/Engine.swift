import AppKit
import CMurmur
import Foundation
import Observation

/// Settings, mirrored from the Rust engine's `Config` (JSON, snake_case keys).
struct Replacement: Codable, Equatable, Identifiable {
    var id = UUID()
    var from: String
    var to: String

    // `id` only identifies rows in the list; it is not part of the saved config.
    private enum CodingKeys: String, CodingKey { case from, to }

    static func == (a: Replacement, b: Replacement) -> Bool { a.from == b.from && a.to == b.to }
}

/// Overrides for dictations into particular apps (`AppProfile` in config.rs).
struct AppProfile: Codable, Equatable, Identifiable {
    enum CleanupMode: String, Codable { case inherit, on, off }
    enum PasteMode: String, Codable { case inherit, paste, copy }

    var id = UUID()
    /// App names as macOS shows them, matched case-insensitively.
    var apps: [String] = []
    var cleanup: CleanupMode = .inherit
    var instructions = ""
    var paste: PasteMode = .inherit
    var block = false

    private enum CodingKeys: String, CodingKey { case apps, cleanup, instructions, paste, block }

    static func == (a: AppProfile, b: AppProfile) -> Bool {
        a.apps == b.apps && a.cleanup == b.cleanup && a.instructions == b.instructions
            && a.paste == b.paste && a.block == b.block
    }
}

struct Config: Codable, Equatable {
    var model: String
    var hotkeyKeyCode: UInt32
    var hotkeyModifiers: UInt32
    var inputDevice: String
    var language: String
    var vocabulary: String
    var cleanup: Bool
    var claudeModel: String
    var claudeTimeoutSecs: UInt64
    var cleanupPrompt: String
    var cleanupInstructions: String
    var replacements: [Replacement]
    var cleanupMinWords: Int
    var localTidy: Bool
    var autoPaste: Bool
    var restoreClipboard: Bool
    var sounds: Bool
    var showIndicator: Bool
    var historyLimit: Int
    var handsFree: Bool
    var profiles: [AppProfile]
    /// `Hotkey.noKeyCode` when no command shortcut is set.
    var commandHotkeyKeyCode: UInt32
    var commandHotkeyModifiers: UInt32
    var commandModel: String
    /// Optional: use the stored Anthropic API key instead of the Claude Code CLI.
    var useApiKey: Bool
    var livePreview: Bool
}

struct Dictation: Codable, Identifiable, Hashable {
    var id: UInt64
    var app: String
    var raw: String
    var text: String
    var cleaned: Bool
    var pasted: Bool
    var audioSecs: Float
    var processingSecs: Float
    /// A voice command: `raw` is the spoken instruction, `text` the result. Absent for dictations.
    var command: Bool?

    var isCommand: Bool { command == true }
    var date: Date { Date(timeIntervalSince1970: Double(id) / 1000) }
    var words: Int { text.split(whereSeparator: \.isWhitespace).count }
}

struct ModelInfo: Codable, Identifiable, Hashable {
    var name: String
    var description: String
    var path: String
    var installed: Bool
    var sizeBytes: UInt64
    var id: String { name }
}

enum EngineState: String, Codable {
    case loading, idle, recording, transcribing, cleaning, thinking, noModel = "no_model"
}

struct DownloadProgress: Equatable {
    var received: UInt64
    var total: UInt64
    var fraction: Double? { total > 0 ? Double(received) / Double(total) : nil }
}

private struct EngineEvent: Decodable {
    var type: String
    var state: EngineState?
    var level: Float?
    var text: String?
    var entry: Dictation?
    var id: UInt64?
    var message: String?
    var name: String?
    var received: UInt64?
    var total: UInt64?
    var done: Bool?
    var error: String?
}

private let decoder: JSONDecoder = {
    let d = JSONDecoder()
    d.keyDecodingStrategy = .convertFromSnakeCase
    return d
}()

private let encoder: JSONEncoder = {
    let e = JSONEncoder()
    e.keyEncodingStrategy = .convertToSnakeCase
    return e
}()

/// Takes ownership of a string returned by murmur_*.
private func take(_ ptr: UnsafeMutablePointer<CChar>?) -> String? {
    guard let ptr else { return nil }
    defer { murmur_free_string(ptr) }
    return String(cString: ptr)
}

/// The app's view of the Rust engine. All state changes happen on the main thread.
@MainActor
@Observable
final class Engine {
    static let shared = Engine()

    private(set) var state: EngineState = .loading
    private(set) var level: Float = 0
    /// Live preview of the words heard so far while recording; display only.
    private(set) var partial = ""
    private(set) var history: [Dictation] = []
    private(set) var models: [ModelInfo] = []
    private(set) var inputDevices: [String] = []
    private(set) var downloads: [String: DownloadProgress] = [:]
    /// Entries whose cleanup is being re-run (not an engine state; a dictation can run meanwhile).
    private(set) var recleaning: Set<Dictation.ID> = []
    private(set) var lastNotice: String?
    private(set) var startError: String?

    /// Edited by the settings UI; saved to the engine shortly after each change.
    var config: Config {
        didSet {
            if config != oldValue { scheduleSave(previous: oldValue) }
        }
    }

    @ObservationIgnored private var saveTask: Task<Void, Never>?
    @ObservationIgnored var onStateChange: ((EngineState, EngineState) -> Void)?
    @ObservationIgnored var onConfigChange: ((Config, Config) -> Void)?

    private init() {
        // Placeholder until start() reads the real settings.
        config = Config(
            model: "", hotkeyKeyCode: 49, hotkeyModifiers: 2048, inputDevice: "", language: "en",
            vocabulary: "", cleanup: true, claudeModel: "haiku", claudeTimeoutSecs: 15,
            cleanupPrompt: "", cleanupInstructions: "", replacements: [], cleanupMinWords: 0, localTidy: true, autoPaste: true, restoreClipboard: true, sounds: true,
            showIndicator: true, historyLimit: 500, handsFree: false, profiles: [],
            commandHotkeyKeyCode: 49, commandHotkeyModifiers: 2560, commandModel: "sonnet",
            useApiKey: false, livePreview: true)
    }

    func start() {
        let callback: murmur_event_cb = { json, _ in
            guard let json else { return }
            let data = Data(String(cString: json).utf8)
            DispatchQueue.main.async {
                MainActor.assumeIsolated { Engine.shared.handle(data) }
            }
        }
        if let error = take(murmur_start(callback, nil)) {
            startError = error
            log("engine failed to start: \(error)")
            return
        }
        if let json = take(murmur_get_config()),
           let cfg = try? decoder.decode(Config.self, from: Data(json.utf8)) {
            // Assign without triggering a save.
            let old = config
            withoutSaving { config = cfg }
            onConfigChange?(old, cfg)
        }
        reloadHistory()
        reloadModels()
        reloadInputDevices()
    }

    // MARK: Events

    private func handle(_ data: Data) {
        guard let event = try? decoder.decode(EngineEvent.self, from: data) else { return }
        switch event.type {
        case "state":
            if let s = event.state, s != state {
                let old = state
                state = s
                if s != .recording {
                    level = 0
                    partial = ""
                }
                onStateChange?(old, s)
            }
        case "level":
            level = event.level ?? 0
        case "partial":
            // A late preview must not reappear once the recording has ended.
            partial = state == .recording ? event.text ?? "" : ""
        case "dictation":
            if let entry = event.entry {
                history.insert(entry, at: 0)
                if history.count > max(config.historyLimit, 0) {
                    history.removeLast(history.count - max(config.historyLimit, 0))
                }
            }
        case "recleaned":
            if let id = event.id {
                recleaning.remove(id)
                if let entry = event.entry, let i = history.firstIndex(where: { $0.id == id }) {
                    history[i] = entry
                }
            }
        case "notice":
            lastNotice = event.message
            if let m = event.message { Notifier.show(m) }
        case "download":
            guard let name = event.name else { return }
            if event.done == true {
                downloads[name] = nil
                reloadModels()
                // The engine selects the first downloaded model itself.
                if let json = take(murmur_get_config()),
                   let cfg = try? decoder.decode(Config.self, from: Data(json.utf8)) {
                    withoutSaving { config.model = cfg.model }
                }
            } else {
                downloads[name] = DownloadProgress(received: event.received ?? 0, total: event.total ?? 0)
            }
        default:
            break
        }
    }

    // MARK: Recording

    func beginRecording(app: String) {
        murmur_begin_recording(app)
    }

    /// Starts recording a voice command; ended and cancelled like a dictation.
    func beginCommand(app: String) {
        murmur_begin_command(app)
    }

    func endRecording() {
        murmur_end_recording()
    }

    func cancelRecording() {
        murmur_cancel_recording()
    }

    // MARK: Settings

    @ObservationIgnored private var suppressSave = false

    private func withoutSaving(_ body: () -> Void) {
        suppressSave = true
        body()
        suppressSave = false
    }

    private func scheduleSave(previous: Config) {
        guard !suppressSave else { return }
        onConfigChange?(previous, config)
        saveTask?.cancel()
        saveTask = Task { [weak self] in
            try? await Task.sleep(for: .milliseconds(400))
            guard !Task.isCancelled else { return }
            self?.saveNow()
        }
    }

    /// Writes a save that is still waiting out its delay (called on quit); no-op otherwise.
    func flushPendingSave() {
        guard saveTask != nil else { return }
        saveNow()
    }

    func saveNow() {
        saveTask?.cancel()
        saveTask = nil
        guard let data = try? encoder.encode(config), let json = String(data: data, encoding: .utf8)
        else { return }
        if let error = take(murmur_set_config(json)) {
            lastNotice = "Could not save settings: \(error)"
            Notifier.show(lastNotice!)
        }
    }

    // MARK: History

    func reloadHistory() {
        guard let json = take(murmur_history(5000)),
              let list = try? decoder.decode([Dictation].self, from: Data(json.utf8))
        else { return }
        history = list
    }

    func delete(_ ids: Set<Dictation.ID>) {
        for id in ids { murmur_delete_history(id) }
        history.removeAll { ids.contains($0.id) }
    }

    /// Re-runs Claude cleanup on an entry's original transcript with the current
    /// settings. The result is copied, not pasted; failures arrive as a notice.
    func reclean(_ id: Dictation.ID) {
        guard !recleaning.contains(id) else { return }
        recleaning.insert(id)
        murmur_reclean(id)
    }

    func clearHistory() {
        murmur_clear_history()
        history = []
    }

    // MARK: Models and devices

    func reloadModels() {
        guard let json = take(murmur_list_models()),
              let list = try? decoder.decode([ModelInfo].self, from: Data(json.utf8))
        else { return }
        models = list
    }

    func download(_ model: ModelInfo) {
        downloads[model.name] = DownloadProgress(received: 0, total: 0)
        murmur_download_model(model.name)
    }

    func reloadInputDevices() {
        guard let json = take(murmur_list_input_devices()),
              let list = try? JSONDecoder().decode([String].self, from: Data(json.utf8))
        else { return }
        inputDevices = list
    }

    // MARK: Misc

    /// Pastes text into the app that has focus.
    func paste(_ text: String) {
        // The Rust side sleeps ~440 ms around the keystroke; keep that off the main thread.
        Task.detached {
            let error = take(murmur_paste_text(text))
            if let error {
                await MainActor.run { Notifier.show("Could not paste: \(error)") }
            }
        }
    }

    func copy(_ text: String) {
        NSPasteboard.general.clearContents()
        NSPasteboard.general.setString(text, forType: .string)
    }

    /// The built-in cleanup system prompt, used while `config.cleanupPrompt` is empty.
    var defaultCleanupPrompt: String { take(murmur_default_cleanup_prompt()) ?? "" }

    // The optional API key lives in the Keychain, handled by the core; the app only
    // ever learns whether one is stored.
    var apiKeyPresent: Bool { murmur_api_key_present() }
    /// Returns an error message, or nil on success.
    func saveApiKey(_ key: String) -> String? { take(murmur_api_key_set(key)) }
    func removeApiKey() -> String? { take(murmur_api_key_clear()) }

    var dataDirectory: URL {
        URL(fileURLWithPath: take(murmur_data_dir()) ?? NSHomeDirectory())
    }

    var logFile: URL {
        URL(fileURLWithPath: take(murmur_log_path()) ?? NSHomeDirectory())
    }

    func log(_ message: String) {
        murmur_log(message)
    }
}
