import AppKit
import Carbon.HIToolbox

/// Turns shortcut presses and releases into start/stop decisions. Pure (time and
/// engine state come in as arguments) so the logic is easy to reason about.
///
/// Hold-to-talk: press begins, release ends. With hands-free on, a release within
/// `tapWindow` of the press "latches": the recording continues, and the next press
/// ends it (its release is swallowed). `latched` can go stale (cancelled with Esc,
/// the engine refused to start, the 10 minute cap), so a press only trusts it while
/// the engine is really recording.
struct ShortcutTrigger {
    enum Action { case none, begin, end }

    static let tapWindow: TimeInterval = 0.3

    private(set) var latched = false
    private var pressedAt: Date?
    private var swallowRelease = false

    mutating func press(recording: Bool, now: Date = Date()) -> Action {
        let wasLatched = latched
        latched = false
        pressedAt = now
        // Stop even if hands-free was switched off meanwhile, so the mic never stays open.
        if wasLatched && recording {
            swallowRelease = true
            return .end
        }
        swallowRelease = false
        return .begin
    }

    mutating func release(handsFree: Bool, now: Date = Date()) -> Action {
        if swallowRelease {
            swallowRelease = false
            return .none
        }
        let tapped = pressedAt.map { now.timeIntervalSince($0) < Self.tapWindow } ?? false
        pressedAt = nil
        if handsFree && tapped {
            latched = true
            return .none
        }
        return .end  // a no-op in the engine when nothing is recording
    }

    /// The engine left the recording state.
    mutating func recordingEnded() { latched = false }
}

/// Hold-to-talk trigger. Either a regular shortcut (Carbon hot key, which reports
/// both press and release) or the Fn/Globe key on its own (a flags-changed monitor,
/// which needs Accessibility access).
///
/// It also owns a temporary Escape hot key that cancels a recording. A Carbon hot
/// key swallows Escape (so the focused app does not also react to it) and needs no
/// Accessibility access, unlike a global NSEvent monitor, which cannot swallow keys.
/// It is registered only while recording (`armCancel`/`disarmCancel`).
@MainActor
final class Hotkey {
    nonisolated static let fnKeyCode: UInt32 = UInt32(kVK_Function)
    private nonisolated static let signature = OSType(0x4D52_4D52)  // 'MRMR'
    private nonisolated static let shortcutID: UInt32 = 1
    private nonisolated static let cancelID: UInt32 = 2
    private nonisolated static let commandID: UInt32 = 3
    /// The command shortcut's key code when none is set (`NO_HOTKEY` in config.rs).
    nonisolated static let noKeyCode: UInt32 = .max

    var onPress: () -> Void = {}
    var onRelease: () -> Void = {}
    var onCancel: () -> Void = {}
    var onCommandPress: () -> Void = {}
    var onCommandRelease: () -> Void = {}

    private var hotKeyRef: EventHotKeyRef?
    private var commandRef: EventHotKeyRef?
    private var cancelRef: EventHotKeyRef?
    private var handlerRef: EventHandlerRef?
    private var flagMonitors: [Any] = []
    private var fnDown = false
    private(set) var registered: (keyCode: UInt32, modifiers: UInt32)?

    /// Returns false when the shortcut is taken by another app.
    @discardableResult
    func register(keyCode: UInt32, modifiers: UInt32) -> Bool {
        unregister()
        if keyCode == Self.fnKeyCode {
            watchFnKey()
            registered = (keyCode, modifiers)
            return true
        }
        installHandlerOnce()
        let id = EventHotKeyID(signature: Self.signature, id: Self.shortcutID)
        let status = RegisterEventHotKey(
            keyCode, modifiers, id, GetApplicationEventTarget(), 0, &hotKeyRef)
        guard status == noErr else {
            hotKeyRef = nil
            return false
        }
        registered = (keyCode, modifiers)
        return true
    }

    /// The voice command shortcut: a regular hot key only (fn stays dictation-only),
    /// hold-to-talk. Returns false when the shortcut is taken.
    @discardableResult
    func registerCommand(keyCode: UInt32, modifiers: UInt32) -> Bool {
        unregisterCommand()
        guard keyCode != Self.noKeyCode, keyCode != Self.fnKeyCode else { return true }
        installHandlerOnce()
        let id = EventHotKeyID(signature: Self.signature, id: Self.commandID)
        let status = RegisterEventHotKey(
            keyCode, modifiers, id, GetApplicationEventTarget(), 0, &commandRef)
        guard status == noErr else {
            commandRef = nil
            return false
        }
        return true
    }

    func unregisterCommand() {
        if let ref = commandRef { UnregisterEventHotKey(ref) }
        commandRef = nil
    }

    /// Start swallowing Escape; it calls `onCancel`. Harmless if already armed.
    func armCancel() {
        guard cancelRef == nil else { return }
        installHandlerOnce()
        let id = EventHotKeyID(signature: Self.signature, id: Self.cancelID)
        var ref: EventHotKeyRef?
        let status = RegisterEventHotKey(
            UInt32(kVK_Escape), 0, id, GetApplicationEventTarget(), 0, &ref)
        cancelRef = status == noErr ? ref : nil
    }

    func disarmCancel() {
        if let ref = cancelRef { UnregisterEventHotKey(ref) }
        cancelRef = nil
    }

    func unregister() {
        if let ref = hotKeyRef {
            UnregisterEventHotKey(ref)
            hotKeyRef = nil
        }
        for m in flagMonitors { NSEvent.removeMonitor(m) }
        flagMonitors = []
        fnDown = false
        registered = nil
    }

    private func installHandlerOnce() {
        guard handlerRef == nil else { return }
        var types = [
            EventTypeSpec(eventClass: OSType(kEventClassKeyboard), eventKind: UInt32(kEventHotKeyPressed)),
            EventTypeSpec(eventClass: OSType(kEventClassKeyboard), eventKind: UInt32(kEventHotKeyReleased)),
        ]
        let selfPtr = Unmanaged.passUnretained(self).toOpaque()
        InstallEventHandler(
            GetApplicationEventTarget(),
            { _, event, userData in
                guard let event, let userData else { return noErr }
                let me = Unmanaged<Hotkey>.fromOpaque(userData).takeUnretainedValue()
                var id = EventHotKeyID()
                let got = GetEventParameter(
                    event, EventParamName(kEventParamDirectObject), EventParamType(typeEventHotKeyID),
                    nil, MemoryLayout<EventHotKeyID>.size, nil, &id)
                guard got == noErr, id.signature == Hotkey.signature else {
                    return OSStatus(eventNotHandledErr)
                }
                let pressed = GetEventKind(event) == UInt32(kEventHotKeyPressed)
                MainActor.assumeIsolated {
                    switch id.id {
                    case Hotkey.shortcutID: if pressed { me.onPress() } else { me.onRelease() }
                    case Hotkey.cancelID: if pressed { me.onCancel() }
                    case Hotkey.commandID: if pressed { me.onCommandPress() } else { me.onCommandRelease() }
                    default: break
                    }
                }
                return noErr
            }, 2, &types, selfPtr, &handlerRef)
    }

    private func watchFnKey() {
        let handle: (NSEvent) -> Void = { [weak self] event in
            guard let self else { return }
            // Only Fn on its own: Fn+arrow etc. stay normal shortcuts.
            let flags = event.modifierFlags.intersection(.deviceIndependentFlagsMask)
            let down = flags.contains(.function) && flags.subtracting([.function, .numericPad]).isEmpty
            if down != self.fnDown {
                self.fnDown = down
                if down { self.onPress() } else { self.onRelease() }
            }
        }
        if let global = NSEvent.addGlobalMonitorForEvents(matching: .flagsChanged, handler: handle) {
            flagMonitors.append(global)
        }
        if let local = NSEvent.addLocalMonitorForEvents(matching: .flagsChanged, handler: { e in
            handle(e)
            return e
        }) {
            flagMonitors.append(local)
        }
    }
}

// MARK: Display

enum Shortcut {
    /// Carbon modifier mask from AppKit flags.
    static func carbonModifiers(_ flags: NSEvent.ModifierFlags) -> UInt32 {
        var m: UInt32 = 0
        if flags.contains(.command) { m |= UInt32(cmdKey) }
        if flags.contains(.shift) { m |= UInt32(shiftKey) }
        if flags.contains(.option) { m |= UInt32(optionKey) }
        if flags.contains(.control) { m |= UInt32(controlKey) }
        return m
    }

    static func display(keyCode: UInt32, modifiers: UInt32) -> String {
        if keyCode == Hotkey.fnKeyCode { return "fn" }
        if keyCode == Hotkey.noKeyCode { return "Not set" }
        var s = ""
        if modifiers & UInt32(controlKey) != 0 { s += "⌃" }
        if modifiers & UInt32(optionKey) != 0 { s += "⌥" }
        if modifiers & UInt32(shiftKey) != 0 { s += "⇧" }
        if modifiers & UInt32(cmdKey) != 0 { s += "⌘" }
        return s + keyName(keyCode)
    }

    private static let special: [Int: String] = [
        kVK_Space: "Space", kVK_Return: "↩", kVK_Tab: "⇥", kVK_Delete: "⌫",
        kVK_ForwardDelete: "⌦", kVK_Escape: "⎋", kVK_LeftArrow: "←", kVK_RightArrow: "→",
        kVK_UpArrow: "↑", kVK_DownArrow: "↓", kVK_Home: "↖", kVK_End: "↘",
        kVK_PageUp: "⇞", kVK_PageDown: "⇟",
        kVK_F1: "F1", kVK_F2: "F2", kVK_F3: "F3", kVK_F4: "F4", kVK_F5: "F5", kVK_F6: "F6",
        kVK_F7: "F7", kVK_F8: "F8", kVK_F9: "F9", kVK_F10: "F10", kVK_F11: "F11",
        kVK_F12: "F12", kVK_F13: "F13", kVK_F14: "F14", kVK_F15: "F15", kVK_F16: "F16",
        kVK_F17: "F17", kVK_F18: "F18", kVK_F19: "F19", kVK_F20: "F20",
    ]

    static func isFunctionKey(_ keyCode: UInt16) -> Bool {
        (special[Int(keyCode)] ?? "").hasPrefix("F") && special[Int(keyCode)]!.count > 1
    }

    /// The key's label in the current keyboard layout.
    static func keyName(_ keyCode: UInt32) -> String {
        if let s = special[Int(keyCode)] { return s }
        guard let source = TISCopyCurrentKeyboardLayoutInputSource()?.takeRetainedValue(),
              let ptr = TISGetInputSourceProperty(source, kTISPropertyUnicodeKeyLayoutData)
        else { return "Key \(keyCode)" }
        let data = Unmanaged<CFData>.fromOpaque(ptr).takeUnretainedValue() as Data
        return data.withUnsafeBytes { raw -> String in
            guard let layout = raw.baseAddress?.assumingMemoryBound(to: UCKeyboardLayout.self)
            else { return "Key \(keyCode)" }
            var dead: UInt32 = 0
            var chars = [UniChar](repeating: 0, count: 4)
            var length = 0
            let status = UCKeyTranslate(
                layout, UInt16(keyCode), UInt16(kUCKeyActionDisplay), 0, UInt32(LMGetKbdType()),
                OptionBits(kUCKeyTranslateNoDeadKeysBit), &dead, chars.count, &length, &chars)
            guard status == noErr, length > 0 else { return "Key \(keyCode)" }
            return String(utf16CodeUnits: chars, count: length).uppercased()
        }
    }
}
