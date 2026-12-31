import SwiftUI

struct SettingsView: View {
    @EnvironmentObject private var library: Library
    @EnvironmentObject private var player: Player
    @State private var settings: Settings?
    @State private var removing: Source?
    @State private var clearing = false

    var body: some View {
        NavigationStack {
            List {
                Section("Sources") {
                    ForEach(library.sources) { source in
                        SourceRow(source: source)
                            .swipeActions {
                                Button("Delete", role: .destructive) { removing = source }
                                Button("Refresh") { Task { await library.refresh(source) } }.tint(.gold)
                            }
                            .contextMenu {
                                Button("Refresh", systemImage: "arrow.clockwise") { Task { await library.refresh(source) } }
                                Button("Delete", systemImage: "trash", role: .destructive) { removing = source }
                            }
                    }
                    Button("Add a source", systemImage: "plus") { player.addingSource = true }
                }
                if let s = settings {
                    Section("Playback") {
                        toggle("Play the next episode", s.autoNextEpisode, "autoNextEpisode")
                        toggle("Hardware decoding", s.hardwareDecoding, "hardwareDecoding")
                    }
                    Section {
                        toggle("Refresh sources by themselves", s.backgroundRefresh, "backgroundRefresh")
                        toggle("Look up posters and ratings online", s.onlineMetadata, "onlineMetadata")
                    } header: { Text("Library") } footer: {
                        Text("Lookups send only titles and years, never your login or playlist.")
                    }
                }
                Section {
                    Button("Clear watch history", role: .destructive) { clearing = true }
                }
                Section("About") {
                    LabeledContent("Version", value: Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "")
                    NavigationLink("Licences") { Licences() }
                }
            }
            .navigationTitle("Settings")
            .miniPlayer(on: .settings)
        }
        .task { settings = try? await Engine.call("settings_get") }
        .sheet(isPresented: $player.addingSource) { AddSource() }
        .confirmationDialog("Delete “\(removing?.name ?? "")”?", isPresented: Binding(get: { removing != nil }, set: { if !$0 { removing = nil } }), titleVisibility: .visible) {
            Button("Delete", role: .destructive) { if let r = removing { Task { await library.remove(r) } } }
        } message: { Text("Its channels, movies and series leave your library, and its login is deleted from this device.") }
        .confirmationDialog("Clear your watch history?", isPresented: $clearing, titleVisibility: .visible) {
            Button("Clear", role: .destructive) { Task { try? await Engine.run("history_clear") } }
        }
    }

    private func toggle(_ name: String, _ on: Bool, _ key: String) -> some View {
        Toggle(name, isOn: Binding(get: { on }, set: { value in
            Task { if let s: Settings = try? await Engine.call("settings_update", ["changes": [key: value]]) { settings = s } }
        }))
    }
}

private struct SourceRow: View {
    @EnvironmentObject private var library: Library
    let source: Source

    var body: some View {
        let progress = source.playlists.compactMap { library.imports[$0.id] }.first
        VStack(alignment: .leading, spacing: 4) {
            Text(source.name)
            if let p = progress, p.running {
                HStack(spacing: 8) {
                    ProgressView().controlSize(.small)
                    Text(p.parsed > 0 ? "Importing, \(p.parsed.formatted()) read" : "Connecting…").font(.footnote).foregroundStyle(.secondary)
                }
            } else if let error = source.playlists.compactMap(\.syncError).first {
                Text(error).font(.footnote).foregroundStyle(.orange)
            } else if let p = progress, p.phase == "ready" {
                Text("\(p.summary.channels.formatted()) channels, \(p.summary.movies.formatted()) movies, \(p.summary.series.formatted()) series")
                    .font(.footnote).foregroundStyle(.secondary)
            }
        }
    }
}

struct AddSource: View {
    private enum Kind: String, CaseIterable { case link = "Playlist link", login = "Login", portal = "Portal" }
    @EnvironmentObject private var library: Library
    @Environment(\.dismiss) private var dismiss
    @State private var kind = Kind.link
    @State private var name = ""
    @State private var address = ""
    @State private var username = ""
    @State private var password = ""
    @State private var mac = ""
    @State private var failure: String?
    @State private var busy = false

    private var complete: Bool {
        let has = !address.trimmingCharacters(in: .whitespaces).isEmpty
        switch kind {
        case .link: return has
        case .login: return has && !username.isEmpty && !password.isEmpty
        case .portal: return has && !mac.isEmpty
        }
    }

    var body: some View {
        NavigationStack {
            Form {
                Picker("Type", selection: $kind) { ForEach(Kind.allCases, id: \.self) { Text($0.rawValue) } }
                    .pickerStyle(.segmented).listRowBackground(Color.clear).listRowInsets(EdgeInsets())
                Section {
                    TextField("Name (optional)", text: $name)
                    TextField(kind == .link ? "https://example.com/list.m3u" : "http://server.example:8080", text: $address)
                        .keyboardType(.URL).textContentType(.URL).textInputAutocapitalization(.never).autocorrectionDisabled()
                    if kind == .login {
                        TextField("Username", text: $username).textInputAutocapitalization(.never).autocorrectionDisabled()
                        SecureField("Password", text: $password)
                    }
                    if kind == .portal {
                        TextField("MAC address", text: $mac).textInputAutocapitalization(.characters).autocorrectionDisabled()
                    }
                } footer: { Text("Links and passwords are kept in this device’s Keychain.") }
                if let failure { Text(failure).foregroundStyle(.orange) }
            }
            .navigationTitle("Add a source")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } }
                ToolbarItem(placement: .confirmationAction) {
                    if busy { ProgressView() } else { Button("Add") { add() }.disabled(!complete) }
                }
            }
        }
        .interactiveDismissDisabled(busy)
    }

    private func add() {
        let place = address.trimmingCharacters(in: .whitespacesAndNewlines)
        let host = URLComponents(string: place.contains("://") ? place : "http://\(place)")?.host
        let given = name.trimmingCharacters(in: .whitespaces)
        busy = true
        failure = nil
        Task {
            defer { busy = false }
            do {
                switch kind {
                case .link:
                    try await library.add(kind: "m3u", name: given.isEmpty ? "Playlist" : given, server: nil, username: nil, secret: ["url": place])
                case .login:
                    try await library.add(kind: "xtream", name: given.isEmpty ? host ?? "Source" : given, server: place,
                                          username: username.trimmingCharacters(in: .whitespaces), secret: ["password": password])
                case .portal:
                    try await library.add(kind: "stalker", name: given.isEmpty ? host ?? "Source" : given, server: place, username: nil,
                                          secret: ["mac": mac.trimmingCharacters(in: .whitespaces)])
                }
                dismiss()
            } catch {
                failure = error.localizedDescription
            }
        }
    }
}

private struct Licences: View {
    private var files: [URL] {
        ["md", "txt", "patch"].flatMap { Bundle.main.urls(forResourcesWithExtension: $0, subdirectory: "licenses") ?? [] }
    }

    var body: some View {
        List(files, id: \.self) { file in
            NavigationLink(file.deletingPathExtension().lastPathComponent) {
                ScrollView {
                    Text((try? String(contentsOf: file, encoding: .utf8)) ?? "").font(.footnote.monospaced()).padding().textSelection(.enabled)
                }
            }
        }
        .navigationTitle("Licences")
    }
}
