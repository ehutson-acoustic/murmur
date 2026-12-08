import AppKit
import SwiftUI

/// The floating pill near the bottom of the screen while Murmur listens or works.
/// It never takes focus, so the paste still lands in the app you were using.
/// The panel is wider than the pill so the pill can grow for the live preview;
/// the transparent rest ignores the mouse like the pill does.
@MainActor
final class IndicatorPanel {
    private var panel: NSPanel?

    func show() {
        let panel = self.panel ?? makePanel()
        self.panel = panel
        position(panel)
        panel.orderFrontRegardless()
    }

    func hide() {
        panel?.orderOut(nil)
    }

    private func makePanel() -> NSPanel {
        let panel = NSPanel(
            contentRect: NSRect(x: 0, y: 0, width: 640, height: 44),
            styleMask: [.nonactivatingPanel, .borderless],
            backing: .buffered, defer: true)
        panel.isFloatingPanel = true
        panel.level = .statusBar
        panel.backgroundColor = .clear
        panel.isOpaque = false
        panel.hasShadow = false
        panel.ignoresMouseEvents = true
        panel.collectionBehavior = [.canJoinAllSpaces, .fullScreenAuxiliary, .stationary]
        let host = NSHostingView(rootView: IndicatorView())
        host.frame = panel.contentRect(forFrameRect: panel.frame)
        panel.contentView = host
        return panel
    }

    /// Bottom centre of the screen with the mouse pointer.
    private func position(_ panel: NSPanel) {
        let mouse = NSEvent.mouseLocation
        let screen = NSScreen.screens.first { $0.frame.contains(mouse) } ?? NSScreen.main
        guard let visible = screen?.visibleFrame else { return }
        let size = panel.frame.size
        panel.setFrameOrigin(NSPoint(x: visible.midX - size.width / 2, y: visible.minY + 48))
    }
}

/// What the pill needs beyond the engine state.
@MainActor @Observable
final class IndicatorModel {
    static let shared = IndicatorModel()
    /// Hands-free recording is running and the next shortcut press ends it.
    var latched = false
    var shortcut = ""
    /// The recording in progress is a voice command.
    var command = false
}

private struct IndicatorView: View {
    @State private var engine = Engine.shared
    @State private var model = IndicatorModel.shared

    var body: some View {
        HStack(spacing: 10) {
            switch engine.state {
            case .recording:
                Circle().fill(.red).frame(width: 8, height: 8)
                LevelBars(level: engine.level)
                if model.command { Text("Command") }
                if !engine.partial.isEmpty {
                    PartialText(text: engine.partial)
                }
                Text(model.latched ? "tap \(model.shortcut) to finish · esc to cancel" : "esc to cancel")
                    .font(.system(size: 11))
                    .foregroundStyle(.secondary)
                    .lineLimit(1)
                    .fixedSize()
            case .transcribing:
                ProgressView().controlSize(.small)
                Text("Transcribing")
            case .cleaning:
                ProgressView().controlSize(.small)
                Text("Cleaning up")
            case .thinking:
                ProgressView().controlSize(.small)
                Text("Thinking…")
            default:
                EmptyView()
            }
        }
        .font(.system(size: 12, weight: .medium))
        .padding(.horizontal, 14)
        .frame(height: 32)
        .background(.regularMaterial, in: Capsule())
        .overlay(Capsule().strokeBorder(.white.opacity(0.15)))
        .frame(maxWidth: .infinity, maxHeight: .infinity)
        .animation(.easeOut(duration: 0.15), value: engine.state)
        .animation(.easeOut(duration: 0.2), value: engine.partial.isEmpty)
    }
}

/// The live preview: the latest words on one line, cut at the head so new words
/// appear at the end. A fixed width keeps the pill from resizing as whisper revises
/// words, and changes cross-fade instead of jumping. The engine only clears the
/// text when the recording ends, so the pill grows once per recording.
private struct PartialText: View {
    var text: String

    var body: some View {
        Text(text)
            .lineLimit(1)
            .truncationMode(.head)
            .frame(width: 280, alignment: .leading)
            .contentTransition(.opacity)
            .animation(.easeInOut(duration: 0.15), value: text)
            .transition(.opacity)
    }
}

/// A small live waveform from the input level.
private struct LevelBars: View {
    var level: Float
    @State private var history = [Float](repeating: 0, count: 16)

    var body: some View {
        HStack(alignment: .center, spacing: 2) {
            ForEach(history.indices, id: \.self) { i in
                Capsule()
                    .fill(.primary.opacity(0.8))
                    .frame(width: 3, height: 3 + CGFloat(min(history[i] * 6, 1)) * 15)
            }
        }
        .frame(height: 18)
        .onChange(of: level) { _, new in
            history.removeFirst()
            history.append(new)
        }
        .animation(.linear(duration: 0.05), value: history)
    }
}
