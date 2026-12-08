import AVFoundation
import AppKit
import ApplicationServices
import Observation
import ServiceManagement
import UserNotifications

/// Microphone, Accessibility, login item and the `claude` CLI: what Murmur needs
/// from the system, and how to ask for it.
@MainActor
@Observable
final class SystemStatus {
    static let shared = SystemStatus()

    private(set) var microphone: AVAuthorizationStatus = .notDetermined
    private(set) var accessibility = false
    private(set) var openAtLogin = false
    private(set) var claudePath: String?

    @ObservationIgnored private var timer: Timer?

    private init() { refresh() }

    var allSet: Bool { microphone == .authorized && accessibility }

    func refresh() {
        microphone = AVCaptureDevice.authorizationStatus(for: .audio)
        accessibility = AXIsProcessTrusted()
        openAtLogin = SMAppService.mainApp.status == .enabled
        claudePath = Self.findClaude()
    }

    /// Polls while something is missing, so the UI updates once the user flips a
    /// switch in System Settings.
    func watch() {
        timer?.invalidate()
        timer = Timer.scheduledTimer(withTimeInterval: 2, repeats: true) { _ in
            MainActor.assumeIsolated {
                let s = SystemStatus.shared
                s.refresh()
                if s.allSet {
                    s.timer?.invalidate()
                    s.timer = nil
                }
            }
        }
    }

    func requestMicrophone() {
        switch microphone {
        case .notDetermined:
            AVCaptureDevice.requestAccess(for: .audio) { _ in
                DispatchQueue.main.async { SystemStatus.shared.refresh() }
            }
        default:
            open("x-apple.systempreferences:com.apple.preference.security?Privacy_Microphone")
        }
    }

    func requestAccessibility() {
        // Not trusted, yet System Settings may still show Murmur switched on: that
        // entry was granted to an earlier build whose signature no longer matches.
        // Toggling it does not refresh the stored signature, so clear it and let the
        // prompt below add the current build afresh.
        if !AXIsProcessTrusted(), let id = Bundle.main.bundleIdentifier {
            let reset = Process()
            reset.executableURL = URL(fileURLWithPath: "/usr/bin/tccutil")
            reset.arguments = ["reset", "Accessibility", id]
            try? reset.run()
            reset.waitUntilExit()
        }
        let key = kAXTrustedCheckOptionPrompt.takeUnretainedValue() as String
        if !AXIsProcessTrustedWithOptions([key: true] as CFDictionary) {
            open("x-apple.systempreferences:com.apple.preference.security?Privacy_Accessibility")
        }
        watch()
    }

    func setOpenAtLogin(_ on: Bool) {
        do {
            if on { try SMAppService.mainApp.register() } else { try SMAppService.mainApp.unregister() }
        } catch {
            Notifier.show("Could not change Open at Login: \(error.localizedDescription)")
        }
        refresh()
    }

    func openKeyboardSettings() {
        open("x-apple.systempreferences:com.apple.Keyboard-Settings.extension")
    }

    private func open(_ url: String) {
        if let u = URL(string: url) { NSWorkspace.shared.open(u) }
    }

    /// Same list and order as `claude_candidates` in core/src/cleanup.rs; keep them in step.
    /// The engine also tries `claude` on PATH, which an app opened from Finder rarely has.
    private static func findClaude() -> String? {
        let home = FileManager.default.homeDirectoryForCurrentUser.path
        let candidates = [
            "\(home)/.local/bin/claude", "\(home)/.claude/local/claude",
            "/opt/homebrew/bin/claude", "/usr/local/bin/claude",
        ]
        return candidates.first { FileManager.default.isExecutableFile(atPath: $0) }
    }
}

/// User-visible messages from the engine, as notifications.
enum Notifier {
    @MainActor private static var authorized: Bool?

    @MainActor static func show(_ message: String) {
        let center = UNUserNotificationCenter.current()
        let post = {
            let content = UNMutableNotificationContent()
            content.title = "Murmur"
            content.body = message
            center.add(UNNotificationRequest(identifier: UUID().uuidString, content: content, trigger: nil))
        }
        if authorized == true {
            post()
            return
        }
        center.requestAuthorization(options: [.alert]) { granted, _ in
            DispatchQueue.main.async {
                MainActor.assumeIsolated { authorized = granted }
                if granted { post() }
            }
        }
    }
}

enum Sounds {
    static func play(_ name: String) {
        NSSound(named: NSSound.Name(name))?.play()
    }
}
