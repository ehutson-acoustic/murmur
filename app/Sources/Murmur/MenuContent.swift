import AppKit
import SwiftUI

/// The icon in the menu bar. Grey while idle (a template image), red while
/// recording, orange while working.
struct MenuBarIcon: View {
    @State private var engine = Engine.shared
    @Environment(\.openWindow) private var openWindow
    @Environment(\.openSettings) private var openSettings

    var body: some View {
        Image(nsImage: image)
            .onAppear {
                Windows.openWindow = openWindow
                Windows.openSettingsAction = openSettings
            }
    }

    private var image: NSImage {
        switch engine.state {
        case .recording: symbol("mic.fill", color: .systemRed)
        case .transcribing, .cleaning: symbol("waveform", color: .systemOrange)
        case .thinking: symbol("sparkles", color: .systemOrange)
        case .loading: symbol("hourglass", color: nil)
        case .noModel: symbol("exclamationmark.triangle", color: nil)
        case .idle: symbol("waveform", color: nil)
        }
    }

    private func symbol(_ name: String, color: NSColor?) -> NSImage {
        var config = NSImage.SymbolConfiguration(pointSize: 14, weight: .medium)
        if let color { config = config.applying(.init(paletteColors: [color])) }
        let image = NSImage(systemSymbolName: name, accessibilityDescription: "Murmur")?
            .withSymbolConfiguration(config) ?? NSImage()
        image.isTemplate = color == nil
        return image
    }
}

struct MenuContent: View {
    @State private var engine = Engine.shared
    @State private var system = SystemStatus.shared

    private var shortcut: String {
        Shortcut.display(keyCode: engine.config.hotkeyKeyCode, modifiers: engine.config.hotkeyModifiers)
    }

    var body: some View {
        Text(statusLine)

        if engine.state == .noModel {
            Button("Choose a Speech Model…") { Windows.settings() }
        }
        if system.microphone != .authorized {
            Button("Allow Microphone Access…") { system.requestMicrophone() }
        }
        if !system.accessibility {
            Button("Allow Accessibility Access (to Paste)…") { system.requestAccessibility() }
        }

        Divider()

        Button("Paste Last Dictation") {
            guard let text = engine.history.first?.text else { return }
            // Let the menu close and focus return to the previous app first.
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.2) { Engine.shared.paste(text) }
        }
        .disabled(engine.history.isEmpty)

        Button("Paste Original Transcript") {
            guard let raw = engine.history.first?.raw else { return }
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.2) { Engine.shared.paste(raw) }
        }
        // A command's `raw` is the spoken instruction, not something to paste.
        .disabled(engine.history.first.map { $0.isCommand || $0.raw == $0.text } ?? true)

        Button(engine.recleaning.isEmpty ? "Clean Up Last Dictation Again" : "Cleaning Up Again…") {
            if let id = engine.history.first?.id { engine.reclean(id) }
        }
        .disabled((engine.history.first?.isCommand ?? true) || !engine.recleaning.isEmpty)

        Menu("Recent Dictations") {
            if engine.history.isEmpty {
                Text("None yet")
            }
            ForEach(engine.history.prefix(10)) { entry in
                Button(preview(entry.text)) { engine.copy(entry.text) }
            }
            if !engine.history.isEmpty {
                Divider()
                Text("Choose one to copy it")
            }
        }

        Button("History…") { Windows.history() }
            .keyboardShortcut("y")

        Divider()

        Toggle("Clean Up with Claude", isOn: $engine.config.cleanup)
        Toggle("Paste Automatically", isOn: $engine.config.autoPaste)
        Picker("Language", selection: $engine.config.language) {
            ForEach(Languages.common, id: \.code) { lang in
                Text(lang.name).tag(lang.code)
            }
        }
        if !engine.inputDevices.isEmpty {
            Picker("Microphone", selection: $engine.config.inputDevice) {
                Text("System Default").tag("")
                ForEach(engine.inputDevices, id: \.self) { Text($0).tag($0) }
            }
        }

        Divider()

        Button("Settings…") { Windows.settings() }
            .keyboardShortcut(",")
        Button("Quit Murmur") { NSApp.terminate(nil) }
            .keyboardShortcut("q")
    }

    private var statusLine: String {
        switch engine.state {
        case .loading: "Loading the speech model…"
        case .noModel: "No speech model"
        case .idle: "Hold \(shortcut) to dictate"
        case .recording: "Listening…"
        case .transcribing: "Transcribing…"
        case .cleaning: "Cleaning up…"
        case .thinking: "Thinking…"
        }
    }

    private func preview(_ text: String) -> String {
        let line = text.replacingOccurrences(of: "\n", with: " ")
        return line.count > 50 ? String(line.prefix(50)) + "…" : line
    }
}

enum Languages {
    struct Language { let code: String; let name: String }

    static let common: [Language] = [
        .init(code: "auto", name: "Detect Automatically"),
        .init(code: "en", name: "English"), .init(code: "de", name: "German"),
        .init(code: "es", name: "Spanish"), .init(code: "fr", name: "French"),
        .init(code: "it", name: "Italian"), .init(code: "pt", name: "Portuguese"),
        .init(code: "nl", name: "Dutch"), .init(code: "pl", name: "Polish"),
        .init(code: "sv", name: "Swedish"), .init(code: "ja", name: "Japanese"),
        .init(code: "ko", name: "Korean"), .init(code: "zh", name: "Chinese"),
        .init(code: "hi", name: "Hindi"), .init(code: "ar", name: "Arabic"),
        .init(code: "ru", name: "Russian"), .init(code: "uk", name: "Ukrainian"),
        .init(code: "tr", name: "Turkish"),
    ]
}
