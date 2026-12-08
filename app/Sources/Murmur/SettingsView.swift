import AppKit
import SwiftUI

struct SettingsView: View {
    var body: some View {
        TabView {
            GeneralSettings()
                .tabItem { Label("General", systemImage: "gearshape") }
            SpeechSettings()
                .tabItem { Label("Speech", systemImage: "waveform") }
            CleanupSettings()
                .tabItem { Label("Cleanup", systemImage: "sparkles") }
            ReplacementSettings()
                .tabItem { Label("Replacements", systemImage: "arrow.left.arrow.right") }
            AppProfileSettings()
                .tabItem { Label("Apps", systemImage: "square.grid.2x2") }
            HistorySettings()
                .tabItem { Label("History", systemImage: "clock") }
        }
        .frame(width: 560)
        .fixedSize(horizontal: false, vertical: true)
    }
}

// MARK: General

private struct GeneralSettings: View {
    @State private var engine = Engine.shared
    @State private var system = SystemStatus.shared

    private var commandClashes: Bool {
        engine.config.commandHotkeyKeyCode == engine.config.hotkeyKeyCode
            && engine.config.commandHotkeyModifiers == engine.config.hotkeyModifiers
    }

    var body: some View {
        Form {
            if !system.allSet || engine.state == .noModel || system.claudePath == nil {
                Section("Setup") {
                    SetupRow(
                        title: "Microphone", ok: system.microphone == .authorized,
                        detail: "To hear you.", action: "Allow…"
                    ) { system.requestMicrophone() }
                    SetupRow(
                        title: "Accessibility", ok: system.accessibility,
                        detail: "To paste into other apps and to use the fn key.",
                        action: "Open Settings…"
                    ) { system.requestAccessibility() }
                    SetupRow(
                        title: "Speech model", ok: engine.state != .noModel,
                        detail: "Choose or download one on the Speech tab.", action: nil
                    ) {}
                    SetupRow(
                        title: "Claude Code CLI", ok: system.claudePath != nil,
                        detail: "Needed for cleanup. Install Claude Code, then sign in once in a terminal.",
                        action: nil
                    ) {}
                }
            }

            Section {
                LabeledContent("Dictation shortcut") {
                    ShortcutRecorder(
                        keyCode: $engine.config.hotkeyKeyCode,
                        modifiers: $engine.config.hotkeyModifiers)
                }
                Toggle(
                    "Use the fn (Globe) key on its own",
                    isOn: Binding(
                        get: { engine.config.hotkeyKeyCode == Hotkey.fnKeyCode },
                        set: { on in
                            engine.config.hotkeyKeyCode = on ? Hotkey.fnKeyCode : 49
                            engine.config.hotkeyModifiers = on ? 0 : 2048
                        }))
                Toggle("Hands-free: tap to start, tap to stop", isOn: $engine.config.handsFree)
                if engine.config.hotkeyKeyCode == Hotkey.fnKeyCode {
                    HStack {
                        Text("Set “Press 🌐 key to” to “Do Nothing” so macOS doesn’t also react.")
                            .font(.caption).foregroundStyle(.secondary)
                        Spacer()
                        Button("Keyboard Settings…") { system.openKeyboardSettings() }
                            .controlSize(.small)
                    }
                }
            } footer: {
                Text(
                    engine.config.handsFree
                        ? "Tap the shortcut to start, tap again to paste. Holding it still works as hold-to-talk. Esc cancels."
                        : "Hold the shortcut while you speak; let go to paste. Esc cancels."
                )
                .font(.caption).foregroundStyle(.secondary)
            }

            Section {
                LabeledContent("Command shortcut") {
                    HStack {
                        ShortcutRecorder(
                            keyCode: $engine.config.commandHotkeyKeyCode,
                            modifiers: $engine.config.commandHotkeyModifiers)
                        if engine.config.commandHotkeyKeyCode != Hotkey.noKeyCode {
                            Button {
                                engine.config.commandHotkeyKeyCode = Hotkey.noKeyCode
                                engine.config.commandHotkeyModifiers = 0
                            } label: {
                                Image(systemName: "xmark.circle.fill")
                            }
                            .buttonStyle(.borderless)
                            .foregroundStyle(.secondary)
                            .help("Turn voice commands off")
                        }
                    }
                }
                if commandClashes {
                    Label("Same as the dictation shortcut; choose another.", systemImage: "exclamationmark.triangle")
                        .font(.caption).foregroundStyle(.orange)
                }
                Picker("Command model", selection: $engine.config.commandModel) {
                    Text("Haiku (fastest)").tag("haiku")
                    Text("Sonnet").tag("sonnet")
                    Text("Opus").tag("opus")
                }
                .disabled(engine.config.commandHotkeyKeyCode == Hotkey.noKeyCode)
            } header: {
                Text("Voice commands")
            } footer: {
                Text(
                    "Select text in any app, hold the command shortcut and say what to do with it "
                        + "(“make this friendlier”, “translate to German”); let go and the selection is "
                        + "replaced. With nothing selected, Claude writes what you ask at the cursor. "
                        + "The selected text and your instruction are sent to Anthropic through `claude -p`. "
                        + "Esc cancels while you speak.")
                .font(.caption).foregroundStyle(.secondary)
            }

            Section {
                Toggle("Paste into the active app", isOn: $engine.config.autoPaste)
                Toggle("Restore the clipboard after pasting", isOn: $engine.config.restoreClipboard)
                    .disabled(!engine.config.autoPaste)
                Toggle("Play sounds", isOn: $engine.config.sounds)
                Toggle("Show the listening indicator", isOn: $engine.config.showIndicator)
                Toggle("Show words in the indicator as you speak", isOn: $engine.config.livePreview)
                    .disabled(!engine.config.showIndicator)
                Toggle(
                    "Open at login",
                    isOn: Binding(get: { system.openAtLogin }, set: { system.setOpenAtLogin($0) }))
            }
        }
        .formStyle(.grouped)
        .onAppear { system.refresh() }
    }
}

private struct SetupRow: View {
    var title: String
    var ok: Bool
    var detail: String
    var action: String?
    var perform: () -> Void

    var body: some View {
        HStack(alignment: .firstTextBaseline) {
            Image(systemName: ok ? "checkmark.circle.fill" : "exclamationmark.circle.fill")
                .foregroundStyle(ok ? .green : .orange)
            VStack(alignment: .leading, spacing: 2) {
                Text(title)
                if !ok { Text(detail).font(.caption).foregroundStyle(.secondary) }
            }
            Spacer()
            if !ok, let action { Button(action, action: perform) }
        }
    }
}

// MARK: Speech

private struct SpeechSettings: View {
    @State private var engine = Engine.shared

    var body: some View {
        Form {
            Section("Model") {
                ForEach(engine.models) { model in
                    ModelRow(model: model)
                }
            }

            Section {
                Picker("Language", selection: $engine.config.language) {
                    ForEach(Languages.common, id: \.code) { Text($0.name).tag($0.code) }
                }
                if engine.config.language != "en", engine.config.model.hasSuffix(".en.bin") {
                    Label("This model only understands English.", systemImage: "exclamationmark.triangle")
                        .font(.caption).foregroundStyle(.orange)
                }
                Picker("Microphone", selection: $engine.config.inputDevice) {
                    Text("System Default").tag("")
                    ForEach(engine.inputDevices, id: \.self) { Text($0).tag($0) }
                }
            }

            Section {
                TextField(
                    "Vocabulary", text: $engine.config.vocabulary,
                    prompt: Text("Names and terms, e.g. Murmur, Kubernetes, Acoustic"), axis: .vertical
                )
                .lineLimit(2...4)
                .labelsHidden()
            } header: {
                Text("Vocabulary")
            } footer: {
                Text("Words the transcriber should expect. Helps with names, products and jargon.")
                    .font(.caption).foregroundStyle(.secondary)
            }
        }
        .formStyle(.grouped)
        .onAppear {
            engine.reloadModels()
            engine.reloadInputDevices()
        }
    }
}

private struct ModelRow: View {
    var model: ModelInfo
    @State private var engine = Engine.shared

    private var selected: Bool { engine.config.model == model.path }

    var body: some View {
        HStack {
            Image(systemName: selected ? "largecircle.fill.circle" : "circle")
                .foregroundStyle(selected ? Color.accentColor : .secondary)
                .onTapGesture { if model.installed { engine.config.model = model.path } }
            VStack(alignment: .leading, spacing: 2) {
                Text(model.name).fontWeight(selected ? .semibold : .regular)
                Text(model.description).font(.caption).foregroundStyle(.secondary)
            }
            Spacer()
            if let progress = engine.downloads[model.name] {
                if let f = progress.fraction {
                    ProgressView(value: f).frame(width: 90)
                } else {
                    ProgressView().controlSize(.small)
                }
            } else if model.installed {
                if !selected {
                    Button("Use") { engine.config.model = model.path }
                }
            } else {
                Button("Download") { engine.download(model) }
            }
        }
        .contentShape(Rectangle())
    }
}

// MARK: Cleanup

private struct CleanupSettings: View {
    @State private var engine = Engine.shared
    @State private var system = SystemStatus.shared
    @State private var apiKeyInput = ""
    @State private var apiKeyStored = Engine.shared.apiKeyPresent
    @State private var apiKeyError: String?

    /// On starts from the built-in prompt so there is something to edit; off clears the override.
    private var customPrompt: Binding<Bool> {
        Binding(
            get: { !engine.config.cleanupPrompt.isEmpty },
            set: { on in engine.config.cleanupPrompt = on ? engine.defaultCleanupPrompt : "" })
    }

    var body: some View {
        Form {
            Section {
                Toggle("Clean up dictations with Claude", isOn: $engine.config.cleanup)
                Picker("Model", selection: $engine.config.claudeModel) {
                    Text("Haiku (fastest)").tag("haiku")
                    Text("Sonnet").tag("sonnet")
                    Text("Opus").tag("opus")
                }
                .disabled(!engine.config.cleanup)
                Stepper(
                    "Give up after \(engine.config.claudeTimeoutSecs) seconds",
                    value: $engine.config.claudeTimeoutSecs, in: 3...60)
                .disabled(!engine.config.cleanup)
                Stepper(value: $engine.config.cleanupMinWords, in: 0...20) {
                    Text(
                        engine.config.cleanupMinWords == 0
                            ? "Clean up every dictation"
                            : "Skip dictations under \(engine.config.cleanupMinWords) words")
                }
                .disabled(!engine.config.cleanup)
                Toggle("Tidy up locally when Claude isn’t used", isOn: $engine.config.localTidy)
            } footer: {
                Text(
                    "Removes filler words and false starts, fixes punctuation and applies spoken formatting. "
                        + "Runs `claude -p` with your Claude Code login; transcripts are sent to Anthropic. "
                        + "If Claude is slow or fails, the raw transcript is pasted. "
                        + "Skipping short dictations pastes them as transcribed, without waiting for Claude. "
                        + "Local tidy-up, in English only, removes “um”, “uh” and stuttered words on this Mac when Claude isn’t used.")
                    .font(.caption).foregroundStyle(.secondary)
            }

            Section {
                TextField(
                    "Instructions", text: $engine.config.cleanupInstructions,
                    prompt: Text("e.g. Use British spelling. Write numbers as digits."), axis: .vertical
                )
                .lineLimit(3...6)
                .labelsHidden()
                .disabled(!engine.config.cleanup)
            } header: {
                Text("Your style")
            }

            Section {
                Toggle("Use a custom prompt", isOn: customPrompt)
                if !engine.config.cleanupPrompt.isEmpty {
                    TextEditor(text: $engine.config.cleanupPrompt)
                        .font(.system(.body, design: .monospaced))
                        .frame(minHeight: 180)
                    Button("Reset to Built-in Prompt") { engine.config.cleanupPrompt = "" }
                }
            } header: {
                Text("System prompt")
            } footer: {
                Text(
                    "Replaces the built-in instructions Claude follows. The transcript arrives in "
                        + "<transcript> tags; tell Claude to reply with the cleaned text only. "
                        + "Your style is still added after this prompt. Clear it to go back to the built-in one. "
                        + "The built-in prompt discards replies much longer than the transcript (Claude answering "
                        + "instead of cleaning up); a custom prompt may ask for longer text, so that check is off.")
                    .font(.caption).foregroundStyle(.secondary)
            }
            .disabled(!engine.config.cleanup)

            Section {
                if apiKeyStored {
                    LabeledContent("API key") {
                        HStack {
                            Text("Stored in your Keychain").foregroundStyle(.secondary)
                            Button("Remove") {
                                apiKeyError = engine.removeApiKey()
                                apiKeyStored = engine.apiKeyPresent
                            }
                        }
                    }
                } else {
                    HStack {
                        SecureField("API key", text: $apiKeyInput, prompt: Text("sk-ant-…"))
                            .labelsHidden()
                        Button("Save") {
                            apiKeyError = engine.saveApiKey(apiKeyInput)
                            if apiKeyError == nil { apiKeyInput = "" }
                            apiKeyStored = engine.apiKeyPresent
                        }
                        .disabled(apiKeyInput.trimmingCharacters(in: .whitespaces).isEmpty)
                    }
                }
                if let apiKeyError {
                    Text(apiKeyError).font(.caption).foregroundStyle(.red)
                }
                Toggle("Use my API key instead of Claude Code", isOn: $engine.config.useApiKey)
                    .disabled(!apiKeyStored)
            } header: {
                Text("Anthropic API key (optional)")
            } footer: {
                Text(
                    "Optional. Without a key Murmur uses your Claude Code login, as before. "
                        + "With a key and this switch on, cleanup and voice commands go straight to the Anthropic API, "
                        + "which skips starting Claude Code; if the API call fails, Murmur falls back to Claude Code. "
                        + "API usage is billed to that key’s account. The key is kept in your Keychain, not in Murmur’s settings.")
                    .font(.caption).foregroundStyle(.secondary)
            }

            if system.claudePath == nil {
                Label(
                    "The claude command was not found. Install Claude Code to use cleanup.",
                    systemImage: "exclamationmark.triangle"
                )
                .foregroundStyle(.orange)
            }
        }
        .formStyle(.grouped)
    }
}

// MARK: Replacements

private struct ReplacementSettings: View {
    @State private var engine = Engine.shared

    var body: some View {
        Form {
            Section {
                ForEach($engine.config.replacements) { $rule in
                    HStack(alignment: .top) {
                        TextField("When I say", text: $rule.from, prompt: Text("When I say"))
                            .labelsHidden()
                            .frame(maxWidth: 190)
                        Image(systemName: "arrow.right").foregroundStyle(.secondary)
                            .padding(.top, 4)
                        TextField("Write", text: $rule.to, prompt: Text("Write"), axis: .vertical)
                            .lineLimit(1...6)
                            .labelsHidden()
                        Button {
                            engine.config.replacements.removeAll { $0.id == rule.id }
                        } label: {
                            Image(systemName: "minus.circle")
                        }
                        .buttonStyle(.borderless)
                        .help("Delete this rule")
                        .padding(.top, 3)
                    }
                }
                Button("Add Replacement", systemImage: "plus") {
                    engine.config.replacements.append(Replacement(from: "", to: ""))
                }
            } footer: {
                Text(
                    "Exact, case-insensitive whole-word replacements, applied before and after cleanup: "
                        + "fix spellings (“acoustic connect” → “Acoustic Connect”) or expand snippets "
                        + "(“insert signature” → a multi-line block). Press Return in the Write field "
                        + "for a new line. The longest match wins. A trailing . , ; : ! ? after a "
                        + "multi-line snippet is dropped.")
                    .font(.caption).foregroundStyle(.secondary)
            }
        }
        .formStyle(.grouped)
    }
}

// MARK: Apps

private struct AppProfileSettings: View {
    @State private var engine = Engine.shared
    @State private var running: [String] = []

    var body: some View {
        Form {
            ForEach($engine.config.profiles) { $profile in
                AppProfileSection(profile: $profile, running: running) {
                    engine.config.profiles.removeAll { $0.id == profile.id }
                }
            }
            Section {
                Menu {
                    ForEach(running, id: \.self) { name in
                        Button(name) { engine.config.profiles.append(AppProfile(apps: [name])) }
                    }
                    if !running.isEmpty { Divider() }
                    Button("Other App") { engine.config.profiles.append(AppProfile()) }
                } label: {
                    Label("Add App", systemImage: "plus")
                }
                .fixedSize()
            } footer: {
                Text(
                    "Change how dictation behaves in particular apps: the app that has focus when you "
                        + "press the shortcut decides. Apps are matched by the name macOS shows for them "
                        + "(separate several with commas). The app’s style is added after Your style on "
                        + "the Cleanup tab. If an app is listed twice, the first one applies.")
                    .font(.caption).foregroundStyle(.secondary)
            }
        }
        .formStyle(.grouped)
        .onAppear { running = Self.runningApps() }
        .onDisappear(perform: tidy)
    }

    /// Names of the apps that are open now and have a Dock icon, Murmur excluded.
    private static func runningApps() -> [String] {
        let names = NSWorkspace.shared.runningApplications
            .filter { $0.activationPolicy == .regular && $0 != NSRunningApplication.current }
            .compactMap(\.localizedName)
        return Array(Set(names)).sorted { $0.localizedCaseInsensitiveCompare($1) == .orderedAscending }
    }

    /// The apps field keeps what was typed (spaces, a trailing comma) so typing works;
    /// tidy the names once editing is over.
    private func tidy() {
        for i in engine.config.profiles.indices {
            let apps = engine.config.profiles[i].apps
                .map { $0.trimmingCharacters(in: .whitespaces) }
                .filter { !$0.isEmpty }
            if apps != engine.config.profiles[i].apps { engine.config.profiles[i].apps = apps }
        }
    }
}

private struct AppProfileSection: View {
    @Binding var profile: AppProfile
    var running: [String]
    var delete: () -> Void
    @State private var engine = Engine.shared

    private var appsText: Binding<String> {
        Binding(
            get: { profile.apps.joined(separator: ",") },
            set: { profile.apps = $0.split(separator: ",", omittingEmptySubsequences: false).map(String.init) })
    }

    private var title: String {
        let names = profile.apps.map { $0.trimmingCharacters(in: .whitespaces) }.filter { !$0.isEmpty }
        return names.isEmpty ? "New app" : names.joined(separator: ", ")
    }

    private var cleansUp: Bool {
        switch profile.cleanup {
        case .on: true
        case .off: false
        case .inherit: engine.config.cleanup
        }
    }

    var body: some View {
        Section {
            LabeledContent("Apps") {
                HStack {
                    TextField("Apps", text: appsText, prompt: Text("e.g. Slack"))
                        .labelsHidden()
                    Menu {
                        ForEach(running.filter { !profile.apps.contains($0) }, id: \.self) { name in
                            Button(name) {
                                profile.apps = profile.apps.filter {
                                    !$0.trimmingCharacters(in: .whitespaces).isEmpty
                                } + [name]
                            }
                        }
                    } label: {
                        Image(systemName: "plus")
                    }
                    .menuStyle(.borderlessButton)
                    .menuIndicator(.hidden)
                    .fixedSize()
                    .help("Add an open app")
                    .disabled(running.isEmpty)
                }
            }
            Toggle("Don’t dictate in these apps", isOn: $profile.block)
            if !profile.block {
                Picker("Cleanup", selection: $profile.cleanup) {
                    Text("As on the Cleanup tab").tag(AppProfile.CleanupMode.inherit)
                    Text("On").tag(AppProfile.CleanupMode.on)
                    Text("Off").tag(AppProfile.CleanupMode.off)
                }
                TextField(
                    "Style", text: $profile.instructions,
                    prompt: Text("e.g. Terse and lowercase, no full stop at the end."), axis: .vertical
                )
                .lineLimit(2...4)
                .disabled(!cleansUp)
                Picker("After dictating", selection: $profile.paste) {
                    Text("As on the General tab").tag(AppProfile.PasteMode.inherit)
                    Text("Paste").tag(AppProfile.PasteMode.paste)
                    Text("Copy only").tag(AppProfile.PasteMode.copy)
                }
            }
        } header: {
            HStack {
                Text(title)
                Spacer()
                Button("Delete", role: .destructive, action: delete)
                    .buttonStyle(.borderless)
                    .controlSize(.small)
            }
        }
    }
}

// MARK: History

private struct HistorySettings: View {
    @State private var engine = Engine.shared
    @State private var confirmClear = false

    var body: some View {
        Form {
            Section {
                Picker("Keep", selection: $engine.config.historyLimit) {
                    Text("Nothing").tag(0)
                    Text("Last 100 dictations").tag(100)
                    Text("Last 500 dictations").tag(500)
                    Text("Last 5,000 dictations").tag(5000)
                }
                LabeledContent("Saved") { Text("\(engine.history.count) dictations") }
            } footer: {
                Text("History is stored only on this Mac.").font(.caption).foregroundStyle(.secondary)
            }
            Section {
                HStack {
                    Button("Show History…") { Windows.history() }
                    Button("Clear History…", role: .destructive) { confirmClear = true }
                        .disabled(engine.history.isEmpty)
                    Spacer()
                    Button("Open Data Folder") { NSWorkspace.shared.open(engine.dataDirectory) }
                    Button("Open Log") { NSWorkspace.shared.open(engine.logFile) }
                }
            }
        }
        .formStyle(.grouped)
        .confirmationDialog("Delete all dictations?", isPresented: $confirmClear) {
            Button("Delete All", role: .destructive) { engine.clearHistory() }
        } message: {
            Text("This can’t be undone.")
        }
    }
}

// MARK: Shortcut recorder

/// A button that shows the shortcut; click it, then press the new combination.
struct ShortcutRecorder: View {
    @Binding var keyCode: UInt32
    @Binding var modifiers: UInt32
    @State private var recording = false
    @State private var monitor: Any?

    var body: some View {
        Button(recording ? "Press a shortcut…" : Shortcut.display(keyCode: keyCode, modifiers: modifiers)) {
            recording ? stop() : start()
        }
        .frame(minWidth: 120)
        .onDisappear(perform: stop)
    }

    private func start() {
        recording = true
        // Stop the global shortcut from swallowing the keys we want to see.
        NotificationCenter.default.post(name: .suspendHotkey, object: true)
        monitor = NSEvent.addLocalMonitorForEvents(matching: .keyDown) { event in
            if event.keyCode == 53 {  // Escape: keep the old shortcut
                stop()
                return nil
            }
            let mods = Shortcut.carbonModifiers(event.modifierFlags)
            // Plain keys would stop working for typing; require a modifier
            // unless it is a function key.
            guard mods != 0 || Shortcut.isFunctionKey(event.keyCode) else {
                NSSound.beep()
                return nil
            }
            keyCode = UInt32(event.keyCode)
            modifiers = mods
            stop()
            return nil
        }
    }

    private func stop() {
        guard recording else { return }
        recording = false
        if let monitor { NSEvent.removeMonitor(monitor) }
        monitor = nil
        NotificationCenter.default.post(name: .suspendHotkey, object: false)
    }
}
