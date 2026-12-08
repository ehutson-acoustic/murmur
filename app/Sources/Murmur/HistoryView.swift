import AppKit
import SwiftUI

struct HistoryView: View {
    @State private var engine = Engine.shared
    @State private var search = ""
    @State private var selection = Set<Dictation.ID>()
    @State private var sortOrder = [KeyPathComparator(\Dictation.id, order: .reverse)]
    @State private var confirmClear = false

    private var rows: [Dictation] {
        let all = engine.history
        let filtered = search.isEmpty
            ? all
            : all.filter {
                $0.text.localizedCaseInsensitiveContains(search)
                    || $0.raw.localizedCaseInsensitiveContains(search)
                    || $0.app.localizedCaseInsensitiveContains(search)
            }
        return filtered.sorted(using: sortOrder)
    }

    private var selected: Dictation? {
        guard selection.count == 1, let id = selection.first else { return nil }
        return engine.history.first { $0.id == id }
    }

    var body: some View {
        VSplitView {
            table
                .frame(minHeight: 200)
            detail
                .frame(minHeight: 120, idealHeight: 160)
        }
        .searchable(text: $search, placement: .toolbar, prompt: "Search dictations")
        .toolbar {
            ToolbarItem {
                Button {
                    if let s = selected { engine.copy(s.text) }
                } label: {
                    Label("Copy", systemImage: "doc.on.doc")
                }
                .disabled(selected == nil)
                .help("Copy the selected dictation")
            }
            ToolbarItem {
                Button {
                    if let s = selected { engine.reclean(s.id) }
                } label: {
                    Label("Clean Up Again", systemImage: "sparkles")
                }
                .disabled(selected.map { $0.isCommand || engine.recleaning.contains($0.id) } ?? true)
                .help("Run Claude cleanup again on the original transcript and copy the result")
            }
            ToolbarItem {
                Button(role: .destructive) {
                    confirmClear = true
                } label: {
                    Label("Clear History", systemImage: "trash")
                }
                .disabled(engine.history.isEmpty)
                .help("Delete all dictations")
            }
        }
        .confirmationDialog("Delete all dictations?", isPresented: $confirmClear) {
            Button("Delete All", role: .destructive) { engine.clearHistory() }
        } message: {
            Text("This can’t be undone.")
        }
        .navigationSubtitle(subtitle)
        .onDeleteCommand { engine.delete(selection) }
    }

    private var subtitle: String {
        let words = engine.history.reduce(0) { $0 + $1.words }
        return "\(engine.history.count) dictations · \(words.formatted()) words"
    }

    private var table: some View {
        Table(rows, selection: $selection, sortOrder: $sortOrder) {
            TableColumn("Time", value: \.id) { entry in
                Text(entry.date, format: .dateTime.month(.abbreviated).day().hour().minute())
                    .foregroundStyle(.secondary)
            }
            .width(min: 90, ideal: 110, max: 140)

            TableColumn("App", value: \.app) { entry in
                Text(entry.app.isEmpty ? "–" : entry.app).foregroundStyle(.secondary)
            }
            .width(min: 60, ideal: 100, max: 160)

            TableColumn("Text", value: \.text) { entry in
                HStack(spacing: 6) {
                    Text(entry.text.replacingOccurrences(of: "\n", with: " ")).lineLimit(1)
                    if entry.isCommand {
                        Image(systemName: "text.cursor").foregroundStyle(.secondary)
                            .help("Voice command: \(entry.raw)")
                    } else if engine.recleaning.contains(entry.id) {
                        ProgressView().controlSize(.small)
                            .help("Cleaning up again…")
                    } else if entry.cleaned {
                        Image(systemName: "sparkles").foregroundStyle(.secondary)
                            .help("Cleaned up by Claude")
                    }
                }
            }
        }
        .contextMenu(forSelectionType: Dictation.ID.self) { ids in
            if let id = ids.first, let entry = engine.history.first(where: { $0.id == id }) {
                Button("Copy") { engine.copy(entry.text) }
                Button(entry.isCommand ? "Copy Spoken Command" : "Copy Original Transcript") {
                    engine.copy(entry.raw)
                }
                if ids.count == 1, !entry.isCommand {
                    Button("Clean Up Again") { engine.reclean(entry.id) }
                        .disabled(engine.recleaning.contains(entry.id))
                }
                Divider()
            }
            Button("Delete", role: .destructive) { engine.delete(ids) }
        } primaryAction: { ids in
            if let id = ids.first, let entry = engine.history.first(where: { $0.id == id }) {
                engine.copy(entry.text)
            }
        }
        .overlay {
            if engine.history.isEmpty {
                ContentUnavailableView(
                    "No dictations yet", systemImage: "waveform",
                    description: Text("Hold your shortcut and speak; dictations show up here."))
            } else if rows.isEmpty {
                ContentUnavailableView.search(text: search)
            }
        }
    }

    @ViewBuilder
    private var detail: some View {
        if let entry = selected {
            ScrollView {
                VStack(alignment: .leading, spacing: 12) {
                    Text(entry.text).textSelection(.enabled)
                    if entry.isCommand {
                        VStack(alignment: .leading, spacing: 4) {
                            Text("Voice command").font(.caption).foregroundStyle(.secondary)
                            Text(entry.raw).foregroundStyle(.secondary).textSelection(.enabled)
                        }
                    } else if entry.cleaned, entry.raw != entry.text {
                        VStack(alignment: .leading, spacing: 4) {
                            Text("Original transcript").font(.caption).foregroundStyle(.secondary)
                            Text(entry.raw).foregroundStyle(.secondary).textSelection(.enabled)
                        }
                    }
                    if engine.recleaning.contains(entry.id) {
                        HStack(spacing: 6) {
                            ProgressView().controlSize(.small)
                            Text("Cleaning up again…").font(.caption).foregroundStyle(.secondary)
                        }
                    } else if !entry.cleaned, !entry.isCommand {
                        Text("Not cleaned up by Claude (cleanup was off, skipped or failed; filler words may have been removed locally). Use Clean Up Again to retry; the result is copied.")
                            .font(.caption).foregroundStyle(.secondary)
                    }
                    Text(meta(entry)).font(.caption).foregroundStyle(.tertiary)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding()
            }
        } else {
            Text(selection.isEmpty ? "Select a dictation" : "\(selection.count) selected")
                .foregroundStyle(.secondary)
                .frame(maxWidth: .infinity, maxHeight: .infinity)
        }
    }

    private func meta(_ e: Dictation) -> String {
        var parts = [
            e.date.formatted(date: .abbreviated, time: .standard),
            String(format: "%.1f s of audio", e.audioSecs),
            String(format: "ready in %.1f s", e.processingSecs),
            "\(e.words) words",
        ]
        if !e.app.isEmpty { parts.insert(e.app, at: 1) }
        parts.append(e.pasted ? "pasted" : "copied")
        return parts.joined(separator: " · ")
    }
}
