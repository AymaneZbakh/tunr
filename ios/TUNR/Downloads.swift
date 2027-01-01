import Combine
import SwiftUI

/// A film or episode kept on the device, or on its way there.
struct Download: Decodable, Identifiable {
    struct Item: Decodable, Equatable {
        let kind: String
        let id: Int
    }

    let id: Int
    let item: Item?
    let title: String
    let subtitle: String?
    let poster: String?
    let language: String?
    let quality: String?
    let state: String
    let bytesTotal: Double?
    let bytesDone: Double
    let waiting: String?
    let error: String?
    let fileExists: Bool

    var fraction: Double { bytesTotal.flatMap { $0 > 0 ? min(1, bytesDone / $0) : nil } ?? 0 }
    var active: Bool { state == "downloading" || state == "queued" }
    var ready: Bool { state == "completed" && fileExists }

    var status: String {
        let size = bytesTotal.map(bytesText) ?? ""
        switch state {
        case "downloading": return (bytesTotal == nil ? "Starting" : "\(bytesText(bytesDone)) of \(size)") + (waiting.map { " · \($0)" } ?? "")
        case "queued": return waiting ?? "Waiting"
        case "paused": return "Paused" + (bytesTotal == nil ? "" : ", \(bytesText(bytesDone)) of \(size)")
        case "completed": return fileExists ? size : "The file is no longer on this device"
        default: return error ?? "It did not work"
        }
    }

    var playing: Playing {
        Playing(kind: item?.kind ?? "file", id: item?.id ?? -id, title: title, subtitle: subtitle, art: poster, file: id)
    }
}

struct SourceSaving: Decodable, Identifiable {
    let providerId: String
    let name: String
    let allowSaving: Bool
    let maxConnections: Int?
    var id: String { providerId }
}

/// What is kept on the device. The engine does the downloading; this follows it
/// and sees to what iOS asks of an app.
@MainActor final class Downloads: ObservableObject {
    static let shared = Downloads()
    @Published private(set) var items: [Download] = []
    private var listening: AnyCancellable?
    private var reading = false
    private var again = false
    private var background = UIBackgroundTaskIdentifier.invalid
    /// Paused because iOS was about to stop the app, to go on once it is back.
    private var stopped: [Int] {
        get { UserDefaults.standard.array(forKey: "downloads-stopped") as? [Int] ?? [] }
        set { UserDefaults.standard.set(newValue, forKey: "downloads-stopped") }
    }

    var active: Bool { items.contains(where: \.active) }

    private init() {
        listening = Engine.events.sink { [weak self] event in
            guard event.name == "media://changed", String(decoding: event.json, as: UTF8.self).contains("downloads") else { return }
            MainActor.assumeIsolated { self?.changed() }
        }
    }

    func start() async {
        struct Folders: Decodable { let downloadDir: String }
        if let folders: Folders = try? await Engine.call("media_settings_get") {
            // Films can be fetched again: they do not belong in the user's iCloud backup.
            var folder = URL(fileURLWithPath: folders.downloadDir, isDirectory: true)
            try? FileManager.default.createDirectory(at: folder, withIntermediateDirectories: true)
            var values = URLResourceValues()
            values.isExcludedFromBackup = true
            try? folder.setResourceValues(values)
        }
        await back()
        await read()
    }

    /// Several changes at once are read once.
    private func changed() {
        again = true
        guard !reading else { return }
        reading = true
        Task {
            while again {
                again = false
                await read()
                try? await Task.sleep(nanoseconds: 300_000_000)
            }
            reading = false
        }
    }

    func read() async {
        if let all: [Download] = try? await Engine.call("downloads_list") { items = all }
        Player.shared.keepAwake()
    }

    func of(_ kind: String, _ id: Int) -> Download? { items.first { $0.item == Download.Item(kind: kind, id: id) } }

    /// The file to play instead of the stream: none when another version is asked for.
    func file(_ kind: String, _ id: Int, language: String? = nil, quality: String? = nil) -> Int? {
        guard let d = of(kind, id), d.ready, language == nil || d.language == nil || d.language == language,
              quality == nil || d.quality == nil || d.quality == quality else { return nil }
        return d.id
    }

    func run(_ command: String, _ args: [String: Any?]) async throws {
        try await Engine.run(command, args)
        await read()
    }

    func remove(_ d: Download) async {
        if Player.shared.now?.file == d.id { Player.shared.stop() }
        if d.state == "completed" { try? await run("download_remove", ["id": d.id, "deleteFile": true]) } else { try? await run("download_cancel", ["id": d.id]) }
    }

    /* ------------------------------------------------------ out of sight */

    /// iOS lets an app go on for about half a minute, then stops it: what is
    /// not finished by then is paused with what it has.
    func leave() {
        guard active, background == .invalid else { return }
        background = UIApplication.shared.beginBackgroundTask(withName: "downloads") { [weak self] in
            MainActor.assumeIsolated { self?.letGo() }
        }
        Task {
            while background != .invalid, active, UIApplication.shared.backgroundTimeRemaining > 8 { try? await Task.sleep(nanoseconds: 1_000_000_000) }
            guard background != .invalid else { return }
            let unfinished = items.filter(\.active).map(\.id)
            stopped = unfinished
            for id in unfinished { try? await Engine.run("download_pause", ["id": id]) }
            try? await Task.sleep(nanoseconds: 500_000_000)
            letGo()
        }
    }

    func back() async {
        letGo()
        let waiting = stopped
        stopped = []
        for id in waiting { try? await Engine.run("download_resume", ["id": id]) }
    }

    private func letGo() {
        guard background != .invalid else { return }
        UIApplication.shared.endBackgroundTask(background)
        background = .invalid
    }
}

/* ---------------------------------------------------------------- pieces */

/// Downloads a film or episode, and then shows how it goes.
struct DownloadButton: View {
    let kind: String
    let id: Int
    var version: Int?
    /// Beside an episode: without glass of its own.
    var small = false
    @ObservedObject private var downloads = Downloads.shared
    @State private var asking: [SourceSaving] = []
    @State private var failure: String?
    @State private var busy = false

    var body: some View {
        content
            .confirmationDialog("Save films and episodes?", isPresented: Binding(get: { !asking.isEmpty }, set: { if !$0 { asking = [] } }), titleVisibility: .visible) {
                ForEach(asking) { s in Button("Allow for \(s.name)") { allow(s) } }
                Button("Cancel", role: .cancel) {}
            } message: {
                Text("Allow this only for a source whose subscription lets you keep what it offers. Protected streams are never saved.")
            }
            .alert("This cannot be downloaded", isPresented: Binding(get: { failure != nil }, set: { if !$0 { failure = nil } })) { Button("OK") {} } message: { Text(failure ?? "") }
    }

    @ViewBuilder private var content: some View {
        if let d = downloads.of(kind, id) {
            let menu = Menu { DownloadActions(download: d) } label: {
                Group {
                    if d.state == "completed" {
                        Image(systemName: d.fileExists ? "checkmark.circle.fill" : "exclamationmark.circle")
                    } else if d.state == "failed" {
                        Image(systemName: "exclamationmark.circle")
                    } else {
                        Ring(share: d.fraction, icon: d.state == "paused" ? "pause.fill" : "arrow.down")
                    }
                }
                .foregroundStyle(Color.gold)
                .frame(width: small ? 44 : nil, height: small ? 44 : nil)
                .contentShape(Rectangle())
            }
            .accessibilityLabel(d.state == "completed" ? "Downloaded" : "Download, \(d.status)")
            if small { menu.menuStyle(.button).buttonStyle(.plain) } else { menu.menuStyle(.button).sideButton() }
        } else {
            let button = Button { add() } label: {
                Group { if busy { ProgressView() } else { Image(systemName: "arrow.down.circle") } }
                    .frame(width: small ? 44 : nil, height: small ? 44 : nil)
                    .contentShape(Rectangle())
            }
            .disabled(busy)
            .accessibilityLabel("Download")
            if small { button.buttonStyle(.plain).foregroundStyle(Color.gold) } else { button.sideButton() }
        }
    }

    private func add() {
        busy = true
        Task {
            defer { busy = false }
            do {
                try await downloads.run("download_add", ["item": ["kind": kind, "id": id], "variant": version])
            } catch {
                // Nothing is saved from a source until its owner allows it.
                let sources: [SourceSaving] = (try? await Engine.call("media_sources")) ?? []
                let off = sources.filter { !$0.allowSaving }
                if error.localizedDescription.hasPrefix("Saving is off"), !off.isEmpty { asking = off } else { failure = error.localizedDescription }
            }
        }
    }

    private func allow(_ s: SourceSaving) {
        Task {
            try? await Engine.run("media_source_set", ["providerId": s.providerId, "allowSaving": true, "maxConnections": s.maxConnections])
            add()
        }
    }
}

private struct Ring: View {
    let share: Double
    let icon: String

    var body: some View {
        ZStack {
            Circle().stroke(Color.primary.opacity(0.15), lineWidth: 2.5)
            Circle().trim(from: 0, to: max(share, 0.03)).stroke(Color.gold, style: StrokeStyle(lineWidth: 2.5, lineCap: .round)).rotationEffect(.degrees(-90))
            Image(systemName: icon).font(.system(size: 9, weight: .bold))
        }
        .frame(width: 21, height: 21)
    }
}

/// What can be done with a download.
private struct DownloadActions: View {
    let download: Download

    var body: some View {
        if download.active { Button("Pause", systemImage: "pause") { run("download_pause") } }
        if download.state == "paused" { Button("Resume", systemImage: "play") { run("download_resume") } }
        if download.state == "failed" { Button("Try again", systemImage: "arrow.clockwise") { run("download_resume") } }
        Button(download.state == "completed" ? "Delete download" : "Cancel download", systemImage: "trash", role: .destructive) {
            Task { await Downloads.shared.remove(download) }
        }
    }

    private func run(_ command: String) { Task { try? await Downloads.shared.run(command, ["id": download.id]) } }
}

/// Everything kept on the device, and what may be.
struct DownloadsPage: View {
    private struct Folder: Decodable {
        let settings: JSON
        let downloadFree: Double?
    }

    @EnvironmentObject private var player: Player
    @EnvironmentObject private var library: Library
    @ObservedObject private var downloads = Downloads.shared
    @State private var sources: [SourceSaving] = []
    @State private var folder: Folder?

    var body: some View {
        SettingsPage("Downloads") {
            if downloads.items.isEmpty {
                Card {
                    VStack(spacing: 10) {
                        Image(systemName: "arrow.down.circle").font(.system(size: 40)).foregroundStyle(Color.gold)
                        Text("Nothing downloaded yet").font(.headline)
                        Text("Tap the arrow on a film or an episode to keep it on this device and watch it without internet.")
                            .font(.subheadline).foregroundStyle(.secondary).multilineTextAlignment(.center)
                    }
                    .frame(maxWidth: .infinity).padding(.vertical, 22)
                }
            } else {
                Card { ForEach(downloads.items) { row($0) } } note: {
                    Text((folder?.downloadFree.map { "\(bytesText($0)) free on this device. " } ?? "") + "Downloads go on while TUNR is open, and pick up where they were when you come back.")
                }
            }
            if !sources.isEmpty {
                Card("Allow saving from") {
                    ForEach(sources) { s in
                        Toggle(s.name, isOn: Binding(get: { s.allowSaving }, set: { set(s, $0) }))
                    }
                    if let settings = folder?.settings.any as? [String: Any], let at = settings["maxDownloads"] as? Int {
                        Choices("Downloads at once", [("1", "1"), ("2", "2"), ("3", "3")], String(at)) { v in
                            var changed = settings
                            changed["maxDownloads"] = Int(v) ?? 2
                            Task { folder = try? await Engine.call("media_settings_set", ["settings": changed]) }
                        }
                    }
                } note: {
                    Text("Only for a source whose subscription lets you keep what it offers. Protected streams are never saved.")
                }
            }
        }
        .task(id: downloads.items.count) {
            folder = try? await Engine.call("media_settings_get")
            sources = (try? await Engine.call("media_sources")) ?? []
        }
    }

    private func row(_ d: Download) -> some View {
        HStack(spacing: 12) {
            Button { player.play(d.playing) } label: {
                HStack(spacing: 14) {
                    Color.primary.opacity(0.07).frame(width: 48, height: 70).overlay { Artwork(url: d.poster, width: 48, mark: true) }
                        .clipShape(RoundedRectangle(cornerRadius: 9, style: .continuous))
                    VStack(alignment: .leading, spacing: 4) {
                        Text(d.title).fontWeight(.medium).foregroundStyle(Color.primary).lineLimit(1)
                        if let s = d.subtitle { Text(s).font(.footnote).foregroundStyle(Color.secondary).lineLimit(1) }
                        if d.active || d.state == "paused" { ProgressView(value: d.fraction) }
                        Text(d.status).font(.footnote.monospacedDigit()).foregroundStyle(d.state == "failed" ? Color.orange : Color.secondary).lineLimit(2)
                    }
                    Spacer(minLength: 0)
                    if d.ready { Image(systemName: "play.circle.fill").font(.title2) }
                }
            }
            .allowsHitTesting(d.ready)
            Menu { DownloadActions(download: d) } label: {
                Image(systemName: "ellipsis").foregroundStyle(Color.gold).frame(width: 36, height: 44).contentShape(Rectangle())
            }
            .menuStyle(.button).buttonStyle(.plain)
            .accessibilityLabel("More for \(d.title)")
        }
    }

    private func set(_ s: SourceSaving, _ on: Bool) {
        Task {
            sources = (try? await Engine.call("media_source_set", ["providerId": s.providerId, "allowSaving": on, "maxConnections": s.maxConnections])) ?? sources
        }
    }
}
