import SwiftUI
import UniformTypeIdentifiers

/// Playlist files the user gave TUNR: its own copies, named from the app's
/// folder, which iOS moves with every update.
enum PlaylistFile {
    private static let folder = "Library/Application Support/playlists"
    private static func url(_ path: String) -> URL { URL(fileURLWithPath: NSHomeDirectory()).appendingPathComponent(path) }

    /// Copies a file chosen in the Files app; gives the copy's place.
    static func keep(_ picked: URL) throws -> String {
        let allowed = picked.startAccessingSecurityScopedResource()
        defer { if allowed { picked.stopAccessingSecurityScopedResource() } }
        try FileManager.default.createDirectory(at: url(folder), withIntermediateDirectories: true)
        let path = "\(folder)/\(UUID().uuidString).m3u"
        try FileManager.default.copyItem(at: picked, to: url(path))
        return path
    }

    static func remove(_ path: String) {
        guard path.hasPrefix(folder + "/"), !path.contains("..") else { return }
        try? FileManager.default.removeItem(at: url(path))
    }
}

/// The account inside an Xtream playlist link (`…/get.php?username=…&password=…`),
/// read as on Windows (`xtreamFromUrl` in SourceDialog.tsx).
struct XtreamLink: Equatable {
    let server: String
    let username: String
    let password: String

    init?(_ text: String) {
        guard var parts = URLComponents(string: text.trimmingCharacters(in: .whitespacesAndNewlines)),
              ["http", "https"].contains(parts.scheme?.lowercased()), parts.host?.isEmpty == false,
              let end = parts.path.range(of: #"/(get|player_api)\.php$"#, options: [.regularExpression, .caseInsensitive]) else { return nil }
        // A plus is a space in a link's details.
        parts.percentEncodedQuery = parts.percentEncodedQuery?.replacingOccurrences(of: "+", with: "%20")
        func value(_ name: String) -> String? { parts.queryItems?.first { $0.name == name }?.value.flatMap { $0.isEmpty ? nil : $0 } }
        guard let username = value("username"), let password = value("password") else { return nil }
        self.username = username
        self.password = password
        parts.path.removeSubrange(end)
        parts.query = nil
        parts.fragment = nil
        parts.user = nil
        parts.password = nil
        guard let server = parts.string else { return nil }
        self.server = server
    }
}

/// The first page, while there is no source.
struct WelcomePage: View {
    @EnvironmentObject private var library: Library
    @EnvironmentObject private var player: Player

    var body: some View {
        NavigationStack {
            ScrollView {
                VStack(spacing: 24) {
                    VStack(spacing: 10) {
                        Wordmark(height: 50).padding(.bottom, 22)
                        Text(library.sources.isEmpty ? "Let’s get you watching" : "Getting your library ready").font(.title.bold())
                        Text("Connect the playlist or account you already have.")
                            .foregroundStyle(.secondary)
                    }
                    .multilineTextAlignment(.center)
                    if let source = library.sources.first {
                        ImportCard(source: source) { library.welcoming = false }
                    } else {
                        SourceForm { _ in }
                        Text("TUNR includes no channels of its own.").font(.footnote).foregroundStyle(.secondary)
                    }
                }
                .padding(20).padding(.top, 12)
                .frame(maxWidth: 560).frame(maxWidth: .infinity)
            }
            .scrollDismissesKeyboard(.interactively)
            .background(alignment: .top) { Glow().frame(height: 520).offset(y: -120).ignoresSafeArea() }
            .background(Backdrop())
            .toolbar {
                ToolbarItem(placement: .topBarTrailing) { Button("Settings", systemImage: "gearshape") { player.welcomeSettings = true } }
            }
        }
    }
}

/// Adds a source from Settings, or changes one.
struct SourceSheet: View {
    var editing: Source?
    @EnvironmentObject private var library: Library
    @Environment(\.dismiss) private var dismiss
    @State private var added: Source?

    var body: some View {
        NavigationStack {
            ScrollView {
                Group {
                    if let added, library.sources.contains(where: { $0.id == added.id }) { ImportCard(source: added) { dismiss() } } else {
                        SourceForm(editing: editing) { if let s = $0 { added = s } else { dismiss() } }
                    }
                }
                .padding(20).frame(maxWidth: 560).frame(maxWidth: .infinity)
            }
            .scrollDismissesKeyboard(.interactively)
            .background(Backdrop())
            .navigationTitle(editing == nil ? "Add a source" : "Edit source")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button(added == nil ? "Cancel" : "Close") { dismiss() } } }
        }
    }
}

struct SourceForm: View {
    private enum Kind: String, CaseIterable { case file = "File", link = "Link", xtream = "Xtream", portal = "Portal" }
    var editing: Source?
    /// The source added, or nothing when one was changed.
    let finished: (Source?) -> Void

    @EnvironmentObject private var library: Library
    @State private var kind = Kind.file
    @State private var name = ""
    @State private var address = ""
    @State private var username = ""
    @State private var password = ""
    @State private var mac = ""
    @State private var file: URL?
    @State private var choosing = false
    @State private var failure: String?
    @State private var busy = false
    /// The playlist link the login was read from.
    @State private var link: String?
    /// A link the user wants as a playlist all the same.
    @State private var asPlaylist: String?

    private var complete: Bool {
        let has = !address.trimmingCharacters(in: .whitespaces).isEmpty
        let changing = editing != nil
        switch kind {
        case .file: return file != nil || changing
        case .link: return has || changing
        case .xtream: return has && !username.isEmpty && (changing || !password.isEmpty)
        case .portal: return has && (changing || !mac.isEmpty)
        }
    }

    var body: some View {
        VStack(spacing: 14) {
            if editing == nil {
                Picker("Type", selection: $kind) { ForEach(Kind.allCases, id: \.self) { Text($0.rawValue) } }.pickerStyle(.segmented)
            }
            if kind == .file { fileButton }
            if kind != .file {
                TextField("Address", text: $address, prompt: Text(verbatim: kind == .link ? "https://example.com/list.m3u" : "http://server.example:8080"))
                    .keyboardType(.URL).textContentType(.URL).textInputAutocapitalization(.never).autocorrectionDisabled().field()
            }
            if kind == .xtream {
                TextField("Username", text: $username).textInputAutocapitalization(.never).autocorrectionDisabled().field()
                SecureField(editing == nil ? "Password" : "Password (unchanged)", text: $password).field()
            }
            if kind == .portal {
                TextField(editing == nil ? "MAC address" : "MAC address (unchanged)", text: $mac)
                    .textInputAutocapitalization(.characters).autocorrectionDisabled().field()
            }
            if kind == .xtream, let link {
                VStack(alignment: .leading, spacing: 4) {
                    Label("This link is an Xtream account", systemImage: "checkmark.circle.fill").font(.subheadline.weight(.semibold)).foregroundStyle(Color.gold)
                    Text("Its details are filled in. TUNR gets categories, episodes and plots this way.").font(.footnote).foregroundStyle(.secondary)
                    Button("Use it as a playlist link") {
                        asPlaylist = link
                        kind = .link
                        address = link
                        username = ""
                        password = ""
                        self.link = nil
                    }
                    .font(.footnote.weight(.semibold)).padding(.top, 2)
                }
                .frame(maxWidth: .infinity, alignment: .leading)
                .padding(14)
                .background(Color.gold.opacity(0.1), in: RoundedRectangle(cornerRadius: 15, style: .continuous))
            }
            TextField("Name (optional)", text: $name).field()
            if let failure { Text(failure).font(.footnote).foregroundStyle(.orange).frame(maxWidth: .infinity, alignment: .leading) }
            Button(action: save) {
                Group { if busy { ProgressView() } else { Text(editing == nil ? "Add playlist" : "Save") } }.frame(maxWidth: .infinity)
            }
            .mainButton()
            .disabled(!complete || busy)
            Text("Links and passwords are kept in this device’s Keychain.").font(.footnote).foregroundStyle(.secondary)
        }
        .padding(18)
        .glass(in: RoundedRectangle(cornerRadius: 28, style: .continuous))
        .onChange(of: address) { [address] new in
            // Pasted, not typed: a typed link is only whole when it is added.
            if new.count > address.count + 8 { recognise(new) }
        }
        .fileImporter(isPresented: $choosing, allowedContentTypes: [.m3uPlaylist, .plainText, .data]) { result in
            switch result {
            case .success(let url):
                file = url
                failure = nil
                if name.isEmpty { name = url.deletingPathExtension().lastPathComponent }
            case .failure(let e): failure = e.localizedDescription
            }
        }
        .onAppear(perform: fill)
        #if DEBUG
        .onReceive(NotificationCenter.default.publisher(for: Trial.paste)) { note in
            kind = .link
            address = note.object as? String ?? ""
        }
        #endif
    }

    private var fileButton: some View {
        Button { choosing = true } label: {
            VStack(spacing: 8) {
                Image(systemName: file == nil ? "arrow.up.doc" : "checkmark.circle.fill").font(.system(size: 34)).foregroundStyle(Color.gold)
                Text(file?.lastPathComponent ?? "Upload a playlist file").font(.headline).lineLimit(1)
                Text(file == nil ? "Choose an M3U or M3U8 file from Files" : "Tap to choose another").font(.footnote).foregroundStyle(.secondary)
            }
            .frame(maxWidth: .infinity, minHeight: 140)
            .background(Color.primary.opacity(0.05), in: RoundedRectangle(cornerRadius: 18, style: .continuous))
            .overlay {
                RoundedRectangle(cornerRadius: 18, style: .continuous)
                    .strokeBorder(Color.gold.opacity(0.6), style: StrokeStyle(lineWidth: 1.5, dash: [7, 6]))
            }
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }

    private func fill() {
        guard let e = editing, name.isEmpty else { return }
        name = e.name
        address = e.config["server"] as? String ?? ""
        username = e.config["username"] as? String ?? ""
        kind = e.kind == "xtream" ? .xtream : e.kind == "stalker" ? .portal : e.config["path"] is String ? .file : .link
    }

    /// Fills in the login when a link holds one.
    private func recognise(_ text: String) {
        guard editing == nil, text != asPlaylist, kind == .link || kind == .xtream, let found = XtreamLink(text) else { return }
        link = text
        kind = .xtream
        address = found.server
        username = found.username
        password = found.password
    }

    private func save() {
        recognise(address)
        let place = address.trimmingCharacters(in: .whitespacesAndNewlines)
        let given = name.trimmingCharacters(in: .whitespaces)
        let host = URLComponents(string: place.contains("://") ? place : "http://\(place)")?.host
        var config = editing?.config ?? [:]
        var secret: [String: Any]?
        let engineKind: String
        switch kind {
        case .file: engineKind = "m3u"
        case .link:
            engineKind = "m3u"
            if !place.isEmpty { secret = ["url": place] }
        case .xtream:
            engineKind = "xtream"
            config["server"] = place
            config["username"] = username.trimmingCharacters(in: .whitespaces)
            if !password.isEmpty { secret = ["password": password] }
        case .portal:
            engineKind = "stalker"
            config["server"] = place
            if !mac.isEmpty { secret = ["mac": mac.trimmingCharacters(in: .whitespaces)] }
        }
        let title = !given.isEmpty ? given : kind == .file || kind == .link ? "Playlist" : host ?? "Source"
        busy = true
        failure = nil
        Task {
            defer { busy = false }
            var copy: String?
            do {
                if kind == .file, let file {
                    let path = try await Task.detached { try PlaylistFile.keep(file) }.value
                    copy = path
                    config["path"] = path
                }
                if let editing {
                    try await library.change(editing, name: title, config: config, secret: secret)
                    finished(nil)
                } else {
                    finished(try await library.add(kind: engineKind, name: title, config: config, secret: secret))
                }
            } catch {
                if let copy { PlaylistFile.remove(copy) }
                failure = error.localizedDescription
            }
        }
    }
}

private extension View {
    func field() -> some View {
        padding(.horizontal, 16).frame(minHeight: 50)
            .background(Color.primary.opacity(0.07), in: RoundedRectangle(cornerRadius: 15, style: .continuous))
    }
}

/// How the reading of a playlist is going, and what came of it.
struct ImportCard: View {
    let source: Source
    /// Closes the card; without it, the card only shows.
    var close: (() -> Void)?
    @EnvironmentObject private var library: Library

    private static let phases = [
        "queued": "Starting", "connecting": "Connecting", "authenticating": "Signing in", "downloading": "Downloading", "parsing": "Reading",
        "importing": "Importing", "finalizing": "Finishing", "ready": "Your library is ready", "failed": "This playlist could not be read", "cancelled": "Stopped",
    ]

    var body: some View {
        let p = library.progress(of: source)
        let phase = p?.phase ?? "queued"
        let over = p?.running == false
        VStack(alignment: .leading, spacing: 16) {
            HStack(spacing: 12) {
                Image(systemName: phase == "ready" ? "checkmark.circle.fill" : over ? "exclamationmark.triangle.fill" : "arrow.down.circle")
                    .font(.title2).foregroundStyle(over && phase != "ready" ? Color.orange : Color.gold)
                VStack(alignment: .leading, spacing: 2) {
                    Text(source.name).font(.headline).lineLimit(1)
                    Text(source.place).font(.footnote).foregroundStyle(.secondary).lineLimit(1)
                }
                Spacer()
                if let f = p?.fraction, !over { Text(f, format: .percent.precision(.fractionLength(0))).font(.headline.monospacedDigit()) }
            }
            if over, phase != "ready" {
                Text(p?.message ?? Self.phases[phase] ?? "").font(.subheadline)
            } else {
                Text(Self.phases[phase] ?? "").font(.subheadline)
                // Without a figure when the size is not known.
                if let f = p?.fraction { ProgressView(value: f) } else { ProgressView().frame(maxWidth: .infinity) }
            }
            HStack {
                count("Channels", p?.summary.channels)
                count("Movies", p?.summary.movies)
                count("Series", p?.summary.series)
            }
            if let p, !over {
                HStack {
                    Text(p.bytes > 0 ? bytesText(p.bytes) + (p.bytesPerSec > 0 ? " · \(bytesText(p.bytesPerSec))/s" : "") : "Waiting for the server")
                    Spacer()
                    Text("\(Int(p.elapsedMs / 1000)) s")
                }
                .font(.footnote.monospacedDigit()).foregroundStyle(.secondary)
            }
            if phase == "ready" {
                if let close { wide("Start watching", main: true, close) }
            } else if over {
                wide("Try again", main: true) { Task { await library.refresh(source) } }
                if close != nil { wide("Remove and start over", main: false) { Task { await library.remove(source) } } }
            } else {
                wide("Stop", main: false) { Task { await library.cancel(source) } }
            }
        }
        .padding(20)
        .glass(in: RoundedRectangle(cornerRadius: 28, style: .continuous))
        .task(id: phase) {
            guard phase == "ready", let close else { return }
            try? await Task.sleep(nanoseconds: 2_500_000_000)
            if !Task.isCancelled { close() }
        }
    }

    private func count(_ name: String, _ n: Int?) -> some View {
        VStack(alignment: .leading, spacing: 2) {
            Text((n ?? 0).formatted()).font(.title3.bold().monospacedDigit())
            Text(name).font(.caption).foregroundStyle(.secondary)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }

    @ViewBuilder private func wide(_ name: String, main: Bool, _ act: @escaping () -> Void) -> some View {
        let button = Button(action: act) { Text(name).frame(maxWidth: .infinity) }
        if main { button.mainButton() } else { button.sideButton() }
    }
}

func bytesText(_ n: Double) -> String { Int64(n).formatted(.byteCount(style: .file, spellsOutZero: false)) }
