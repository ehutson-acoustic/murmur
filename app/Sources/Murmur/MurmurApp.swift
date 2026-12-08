import AppKit
import SwiftUI

@main
struct MurmurApp: App {
    @NSApplicationDelegateAdaptor(AppDelegate.self) private var delegate

    var body: some Scene {
        MenuBarExtra {
            MenuContent()
        } label: {
            MenuBarIcon()
        }
        .menuBarExtraStyle(.menu)

        Settings {
            SettingsView()
                .appWindow()
        }

        Window("History", id: WindowID.history) {
            HistoryView()
                .appWindow()
        }
        .defaultSize(width: 760, height: 480)
    }
}

enum WindowID {
    static let history = "history"
}

/// Opens windows from places without a SwiftUI environment (the app delegate).
/// The menu-bar label is on screen from launch, so it hands over its actions.
@MainActor
enum Windows {
    static var openWindow: OpenWindowAction?
    static var openSettingsAction: OpenSettingsAction?

    static func settings() {
        NSApp.activate()
        openSettingsAction?()
    }

    static func history() {
        NSApp.activate()
        openWindow?(id: WindowID.history)
    }
}

@MainActor
final class AppDelegate: NSObject, NSApplicationDelegate {
    private let hotkey = Hotkey()
    private let indicator = IndicatorPanel()
    private var hotkeySuspended = false
    private var trigger = ShortcutTrigger()

    func applicationDidFinishLaunching(_ notification: Notification) {
        if isAlreadyRunning() {
            NSApp.terminate(nil)
            return
        }

        let engine = Engine.shared
        engine.onConfigChange = { [weak self] old, new in
            guard let self else { return }
            if old.hotkeyKeyCode != new.hotkeyKeyCode || old.hotkeyModifiers != new.hotkeyModifiers {
                self.registerHotkey(new)
            }
        }
        engine.onStateChange = { [weak self] old, new in self?.stateChanged(from: old, to: new) }
        engine.start()

        hotkey.onPress = { [weak self] in
            guard let self else { return }
            let action = self.trigger.press(recording: Engine.shared.state == .recording)
            self.perform(action)
        }
        hotkey.onRelease = { [weak self] in
            guard let self else { return }
            let action = self.trigger.release(handsFree: Engine.shared.config.handsFree)
            self.perform(action)
        }
        hotkey.onCancel = { Engine.shared.cancelRecording() }
        registerHotkey(engine.config)

        let status = SystemStatus.shared
        status.refresh()
        if !status.allSet || engine.state == .noModel || engine.startError != nil {
            status.watch()
            // Give the menu-bar label a moment to hand over the window actions.
            DispatchQueue.main.asyncAfter(deadline: .now() + 0.5) { Windows.settings() }
        }

        NotificationCenter.default.addObserver(
            forName: .suspendHotkey, object: nil, queue: .main
        ) { [weak self] note in
            MainActor.assumeIsolated {
                guard let self else { return }
                let suspend = note.object as? Bool ?? false
                self.hotkeySuspended = suspend
                if suspend {
                    self.cancelIfRecording()
                    self.hotkey.unregister()
                } else { self.registerHotkey(Engine.shared.config) }
            }
        }
    }

    private func perform(_ action: ShortcutTrigger.Action) {
        switch action {
        case .begin:
            let app = NSWorkspace.shared.frontmostApplication?.localizedName ?? ""
            Engine.shared.beginRecording(app: app)
        case .end:
            Engine.shared.endRecording()
        case .none:
            break
        }
        IndicatorModel.shared.latched = trigger.latched
    }

    private func registerHotkey(_ cfg: Config) {
        guard !hotkeySuspended else { return }
        cancelIfRecording()
        IndicatorModel.shared.shortcut = Shortcut.display(
            keyCode: cfg.hotkeyKeyCode, modifiers: cfg.hotkeyModifiers)
        if !hotkey.register(keyCode: cfg.hotkeyKeyCode, modifiers: cfg.hotkeyModifiers) {
            let name = Shortcut.display(keyCode: cfg.hotkeyKeyCode, modifiers: cfg.hotkeyModifiers)
            Notifier.show("\(name) is used by another app. Choose another shortcut in Settings.")
        }
    }

    /// Unregistering the hotkey mid-recording would swallow the release event and leave the mic open.
    private func cancelIfRecording() {
        if Engine.shared.state == .recording { Engine.shared.cancelRecording() }
    }

    func applicationWillTerminate(_ notification: Notification) {
        Engine.shared.flushPendingSave()
    }

    private func stateChanged(from old: EngineState, to new: EngineState) {
        let cfg = Engine.shared.config
        if cfg.sounds {
            if new == .recording { Sounds.play("Tink") }
            if old == .recording { Sounds.play("Pop") }
        }
        // Escape is only ours while recording.
        if new == .recording { hotkey.armCancel() }
        if old == .recording {
            hotkey.disarmCancel()
            trigger.recordingEnded()
            IndicatorModel.shared.latched = false
        }
        switch new {
        case .recording, .transcribing, .cleaning:
            if cfg.showIndicator { indicator.show() }
        default:
            indicator.hide()
        }
    }

    private func isAlreadyRunning() -> Bool {
        guard let id = Bundle.main.bundleIdentifier else { return false }
        let others = NSRunningApplication.runningApplications(withBundleIdentifier: id)
            .filter { $0 != NSRunningApplication.current }
        others.first?.activate()
        return !others.isEmpty
    }
}

extension Notification.Name {
    /// Posted with `true` while the shortcut recorder is listening, `false` after.
    static let suspendHotkey = Notification.Name("MurmurSuspendHotkey")
}

// MARK: Windows in a menu-bar app

/// A menu-bar app has no Dock icon. While one of its windows is open it becomes a
/// regular app, so the window can be found with ⌘-Tab and comes to the front.
private struct AppWindow: ViewModifier {
    @MainActor static var open = 0

    func body(content: Content) -> some View {
        content
            .onAppear {
                Self.open += 1
                NSApp.setActivationPolicy(.regular)
                NSApp.activate()
            }
            .onDisappear {
                Self.open -= 1
                if Self.open <= 0 {
                    Self.open = 0
                    NSApp.setActivationPolicy(.accessory)
                }
            }
    }
}

extension View {
    func appWindow() -> some View { modifier(AppWindow()) }
}
