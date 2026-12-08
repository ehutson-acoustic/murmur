import AppKit
import Carbon.HIToolbox

/// Hold-to-talk trigger. Either a regular shortcut (Carbon hot key, which reports
/// both press and release) or the Fn/Globe key on its own (a flags-changed monitor,
/// which needs Accessibility access).
@MainActor
final class Hotkey {
    nonisolated static let fnKeyCode: UInt32 = UInt32(kVK_Function)

    var onPress: () -> Void = {}
    var onRelease: () -> Void = {}

    private var hotKeyRef: EventHotKeyRef?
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
        let id = EventHotKeyID(signature: OSType(0x4D52_4D52), id: 1)  // 'MRMR'
        let status = RegisterEventHotKey(
            keyCode, modifiers, id, GetApplicationEventTarget(), 0, &hotKeyRef)
        guard status == noErr else {
            hotKeyRef = nil
            return false
        }
        registered = (keyCode, modifiers)
        return true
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
                let pressed = GetEventKind(event) == UInt32(kEventHotKeyPressed)
                MainActor.assumeIsolated {
                    if pressed { me.onPress() } else { me.onRelease() }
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
