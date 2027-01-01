import SwiftUI

/// The saved settings, the same as the Windows app's.
@MainActor final class Prefs: ObservableObject {
    static let shared = Prefs()
    @Published private(set) var now: Settings?

    func load() async { if let s: Settings = try? await Engine.call("settings_get") { take(s) } }

    func set(_ changes: [String: Any]) async {
        if let s: Settings = try? await Engine.call("settings_update", ["changes": changes]) { take(s) } else { await load() }
    }

    private func take(_ s: Settings) {
        now = s
        Look.shared.use(theme: s.theme, motion: s.motion)
    }
}

/// The pages of Settings.
enum Pane: Hashable {
    case general, playback, privacy, guide, metadata, storage, about
    case locked, groups, unmatched, licences
    case licence(URL)
}

struct SettingsView: View {
    @EnvironmentObject private var library: Library
    @EnvironmentObject private var player: Player
    @State private var removing: Source?
    @State private var editing: Source?

    var body: some View {
        NavigationStack(path: $player.settingsPath) {
            SettingsPage("Settings") {
                Section("Sources") {
                    ForEach(library.sources) { source in
                        row(source)
                            .swipeActions {
                                Button("Delete", role: .destructive) { removing = source }
                                Button("Refresh") { Task { await library.refresh(source) } }.tint(.gold)
                            }
                    }
                    Button("Add a source", systemImage: "plus") { player.addingSource = true }
                    link("Playlist groups", "square.grid.2x2", .groups)
                }
                Section {
                    link("General", "paintpalette", .general)
                    link("Playback", "play.rectangle", .playback)
                    link("TV guide", "calendar", .guide)
                    link("Posters and ratings", "star", .metadata)
                    link("Privacy and parental lock", "lock", .privacy)
                    link("Storage and backups", "internaldrive", .storage)
                    link("About", "info.circle", .about)
                }
            }
            .navigationDestination(for: Pane.self) { pane in
                switch pane {
                case .general: GeneralSettings()
                case .playback: PlaybackSettings()
                case .privacy: PrivacySettings()
                case .guide: GuideSettings()
                case .metadata: MetadataSettings()
                case .storage: StorageSettings()
                case .about: AboutSettings()
                case .locked: LockedCategories()
                case .groups: GroupKinds()
                case .unmatched: UnmatchedGuide()
                case .licences: Licences()
                case .licence(let file):
                    ScrollView {
                        Text((try? String(contentsOf: file, encoding: .utf8)) ?? "").font(.footnote.monospaced()).padding().textSelection(.enabled)
                    }
                    .background(Color.ground)
                }
            }
        }
        .miniPlayer(on: .settings)
        .sheet(isPresented: $player.addingSource) { SourceSheet() }
        .sheet(item: $editing) { SourceSheet(editing: $0) }
        .confirmationDialog("Delete “\(removing?.name ?? "")”?", isPresented: Binding(get: { removing != nil }, set: { if !$0 { removing = nil } }),
                            titleVisibility: .visible, presenting: removing) { source in
            Button("Delete", role: .destructive) { Task { await library.remove(source) } }
        } message: { _ in Text("Its channels, movies and series leave your library, and its login is deleted from this device.") }
    }

    private func link(_ name: String, _ icon: String, _ pane: Pane) -> some View {
        NavigationLink(value: pane) { Label { Text(name) } icon: { Image(systemName: icon).foregroundStyle(Color.gold) } }
    }

    private func row(_ source: Source) -> some View {
        HStack {
            VStack(alignment: .leading, spacing: 4) {
                Text(source.name).foregroundStyle(source.enabled ? .primary : .secondary)
                if let p = library.progress(of: source), p.running {
                    if let f = p.fraction { ProgressView(value: f) }
                    Text(p.parsed > 0 ? "Importing, \(p.parsed.formatted()) read" : "Connecting…").font(.footnote).foregroundStyle(.secondary)
                } else if let error = source.playlists.compactMap(\.syncError).first {
                    Text(error).font(.footnote).foregroundStyle(.orange)
                } else {
                    Text(source.enabled ? source.place : "Turned off").font(.footnote).foregroundStyle(.secondary)
                }
            }
            Spacer()
            Menu {
                Button("Refresh", systemImage: "arrow.clockwise") { Task { await library.refresh(source) } }
                Button("Edit", systemImage: "pencil") { editing = source }
                Button(source.enabled ? "Turn off" : "Turn on", systemImage: "power") { Task { await library.turn(source, on: !source.enabled) } }
                Button("Delete", systemImage: "trash", role: .destructive) { removing = source }
            } label: {
                Image(systemName: "ellipsis.circle").frame(width: 44, height: 44).accessibilityLabel("More for \(source.name)")
            }
        }
    }
}

/* ---------------------------------------------------------------- pieces */

/// A list of settings in the theme's colours.
struct SettingsPage<Content: View>: View {
    let title: String
    @ViewBuilder let content: Content

    init(_ title: String, @ViewBuilder content: () -> Content) {
        self.title = title
        self.content = content()
    }

    var body: some View {
        List { Group { content }.listRowBackground(Color.surface) }
            .scrollContentBackground(.hidden)
            .background(Color.ground)
            .navigationTitle(title)
            .navigationBarTitleDisplayMode(title == "Settings" ? .large : .inline)
    }
}

/// A row that does one thing, asking first when it removes something.
private struct ActionRow: View {
    let name: String
    var note: String?
    /// What to ask before doing it.
    var ask: String?
    var role: ButtonRole?
    let act: () async throws -> String
    @State private var asking = false
    @State private var busy = false
    @State private var said: String?

    var body: some View {
        Button(role: role) { if ask == nil { go() } else { asking = true } } label: {
            VStack(alignment: .leading, spacing: 3) {
                HStack {
                    Text(name)
                    Spacer()
                    if busy { ProgressView() }
                }
                if let text = said ?? note { Text(text).font(.footnote).foregroundStyle(.secondary) }
            }
        }
        .disabled(busy)
        .confirmationDialog(name, isPresented: $asking, titleVisibility: .visible) {
            Button(name, role: .destructive, action: go)
        } message: { Text(ask ?? "") }
    }

    private func go() {
        busy = true
        Task {
            do { said = try await act() } catch { said = error.localizedDescription }
            busy = false
        }
    }
}

private func removed(_ command: String, _ args: [String: Any?], _ what: String) async throws -> String {
    let n: Int = try await Engine.call(command, args)
    return "Removed \(n.formatted()) \(what)"
}

private struct Choices: View {
    let name: String
    let options: [(String, String)]
    let value: String
    let set: (String) -> Void

    init(_ name: String, _ options: [(String, String)], _ value: String, _ set: @escaping (String) -> Void) {
        self.name = name
        self.options = options
        self.value = value
        self.set = set
    }

    var body: some View {
        Picker(name, selection: Binding(get: { value }, set: set)) {
            ForEach(options, id: \.0) { Text($0.1).tag($0.0) }
        }
    }
}

@MainActor private func save(_ key: String) -> (String) -> Void { { v in Task { await Prefs.shared.set([key: v]) } } }

private struct Switch: View {
    let name: String
    let on: Bool
    let key: String

    init(_ name: String, _ on: Bool, _ key: String) {
        self.name = name
        self.on = on
        self.key = key
    }

    var body: some View {
        Toggle(name, isOn: Binding(get: { on }, set: { v in Task { await Prefs.shared.set([key: v]) } }))
    }
}

private let kindNames = ["live": "Live TV", "movie": "Movies", "series": "Series"]

private let offsets: [(String, String)] = (-24 ... 24).map { i in
    let m = abs(i) * 30
    return (String(i * 30), i == 0 ? "None" : "\(i > 0 ? "+" : "−")\(m / 60):\(m % 60 == 0 ? "00" : "30") h")
}

/* --------------------------------------------------------------- general */

private struct GeneralSettings: View {
    @ObservedObject private var prefs = Prefs.shared
    @EnvironmentObject private var look: Look

    var body: some View {
        SettingsPage("General") {
            Section {
                LazyVGrid(columns: [GridItem(.adaptive(minimum: 92), spacing: 12)], spacing: 12) {
                    ForEach(Theme.all) { theme in
                        Button { Task { await prefs.set(["theme": theme.id]) } } label: { sample(theme) }
                            .buttonStyle(.plain)
                            .accessibilityAddTraits(theme.id == look.theme ? .isSelected : [])
                    }
                }
                .padding(.vertical, 8)
            } header: { Text("Theme") } footer: { Text("Films and channels always play on black, whichever you choose.") }
            if let s = prefs.now {
                Section {
                    Choices("Motion", [("system", "Match this device"), ("full", "Always animate"), ("reduced", "Reduce motion")], s.motion, save("motion"))
                }
            }
        }
    }

    private func sample(_ theme: Theme) -> some View {
        VStack(spacing: 6) {
            RoundedRectangle(cornerRadius: 14, style: .continuous).fill(theme.ground)
                .frame(height: 64)
                .overlay(alignment: .bottom) {
                    HStack(spacing: 6) {
                        Capsule().fill(theme.accent).frame(width: 26, height: 8)
                        Capsule().fill(theme.surface).frame(height: 8)
                    }
                    .padding(10)
                }
                .overlay {
                    RoundedRectangle(cornerRadius: 14, style: .continuous)
                        .strokeBorder(theme.id == look.theme ? Color.gold : Color.primary.opacity(0.15), lineWidth: theme.id == look.theme ? 2.5 : 1)
                }
            Text(theme.name).font(.caption)
        }
        .contentShape(Rectangle())
    }
}

/* -------------------------------------------------------------- playback */

private struct PlaybackSettings: View {
    @ObservedObject private var prefs = Prefs.shared
    private static let languages = [
        ("none", "No preference"), ("en", "English"), ("fr", "French"), ("de", "German"), ("es", "Spanish"), ("it", "Italian"),
        ("pt", "Portuguese"), ("nl", "Dutch"), ("ar", "Arabic"), ("tr", "Turkish"), ("pl", "Polish"),
    ]

    var body: some View {
        SettingsPage("Playback") {
            if let s = prefs.now {
                Section("Playback") {
                    Switch("Hardware decoding", s.hardwareDecoding, "hardwareDecoding")
                    Choices("Buffering", [("automatic", "Automatic"), ("lowLatency", "Low latency"), ("balanced", "Balanced"), ("stableConnection", "Stable connection")],
                            s.bufferProfile, save("bufferProfile"))
                    Choices("Deinterlacing", [("auto", "Automatic"), ("on", "Always"), ("off", "Off")], s.deinterlace, save("deinterlace"))
                    Choices("HDR tone mapping", [("auto", "Automatic"), ("balanced", "Balanced"), ("detailed", "Detailed highlights"), ("clip", "Bright")],
                            s.toneMapping, save("toneMapping"))
                    Switch("Scene brightness analysis", s.dynamicPeak, "dynamicPeak")
                    Switch("Play the next episode", s.autoNextEpisode, "autoNextEpisode")
                }
                Section("Subtitles") {
                    Switch("Always show subtitles", s.subtitlesAlways, "subtitlesAlways")
                    Choices("Language", Self.languages, s.subtitleLanguage ?? "none", language("subtitleLanguage"))
                    Choices("Size", [("small", "Small"), ("medium", "Medium"), ("large", "Large"), ("extraLarge", "Extra large")], s.subtitleStyle.size) { v in style { $0.size = v } }
                    Choices("Colour", [("white", "White"), ("yellow", "Yellow"), ("champagne", "Champagne")], s.subtitleStyle.color) { v in style { $0.color = v } }
                    Choices("Background", [("outline", "Outline"), ("shadow", "Shadow"), ("box", "Dark box")], s.subtitleStyle.background) { v in style { $0.background = v } }
                    Toggle("Raise above the bottom edge", isOn: Binding(get: { s.subtitleStyle.raised }, set: { v in style { $0.raised = v } }))
                }
                Section {
                    Choices("Preferred language", Self.languages, s.preferredLanguage ?? "none", language("preferredLanguage"))
                    Choices("Preferred quality", [("auto", "Automatic"), ("best", "Highest"), ("fhd", "Full HD"), ("hd", "HD"), ("sd", "SD (saves data)")],
                            s.preferredQuality, save("preferredQuality"))
                    Switch("Refresh sources by themselves", s.backgroundRefresh, "backgroundRefresh")
                    Choices("Refresh after", [("6", "6 hours"), ("12", "12 hours"), ("24", "1 day"), ("72", "3 days"), ("168", "1 week")], String(s.refreshHours)) { v in
                        Task { await prefs.set(["refreshHours": Int(v) ?? 24]) }
                    }
                } header: { Text("Versions and sources") } footer: {
                    Text("When a title comes in several versions, TUNR shows it once and plays the one that matches these best.")
                }
            }
        }
        .task { await prefs.load() }
    }

    private func language(_ key: String) -> (String) -> Void {
        { v in Task { await prefs.set([key: v == "none" ? NSNull() as Any : v]) } }
    }

    private func style(_ change: (inout SubtitleStyle) -> Void) {
        guard var style = prefs.now?.subtitleStyle else { return }
        change(&style)
        let json = style.json
        Task { await prefs.set(["subtitleStyle": json]) }
    }
}

/* --------------------------------------------------------------- privacy */

private struct PrivacySettings: View {
    @State private var lock: ParentalStatus?
    @State private var pin = ""
    @State private var again = ""
    @State private var failure: String?

    var body: some View {
        SettingsPage("Privacy") {
            Section {
                ActionRow(name: "Clear watch history", ask: "Resume points and watched marks are kept.", role: .destructive) {
                    try await removed("history_clear_kind", ["kind": nil], "entries")
                }
                ActionRow(name: "Clear resume points", ask: "Movies and episodes start from the beginning and lose their watched marks.", role: .destructive) {
                    try await removed("progress_clear", [:], "resume points")
                }
                ActionRow(name: "Clear recent searches") {
                    try await removed("search_forget", ["text": nil], "searches")
                }
            } header: { Text("Viewing activity") } footer: { Text("Kept only on this device. Nothing is sent anywhere.") }
            Section {
                if let lock {
                    if !lock.pinSet {
                        code("New PIN, 4 to 8 digits", $pin)
                        code("Repeat the PIN", $again)
                        Button("Set PIN") { run("parental_set_pin", ["current": nil, "pin": pin]) }.disabled(pin.count < 4 || pin != again)
                    } else if lock.engaged {
                        code("PIN", $pin)
                        Button("Unlock") { run("parental_unlock", ["pin": pin]) }.disabled(pin.count < 4)
                    } else {
                        Button("Lock now") { run("parental_lock", [:]) }
                        code("Current PIN", $pin)
                        code("New PIN", $again)
                        Button("Change PIN") { run("parental_set_pin", ["current": pin, "pin": again]) }.disabled(pin.count < 4 || again.count < 4)
                        Button("Remove PIN", role: .destructive) { run("parental_remove_pin", ["current": pin]) }.disabled(pin.count < 4)
                    }
                    if !lock.engaged { NavigationLink("Locked categories", value: Pane.locked) }
                }
                if let failure { Text(failure).font(.footnote).foregroundStyle(.orange) }
            } header: { Text("Parental lock") } footer: {
                Text("Locked categories disappear everywhere and cannot be played until the PIN is entered. TUNR locks again each time it starts.")
            }
        }
        .task { await read() }
    }

    private func code(_ name: String, _ text: Binding<String>) -> some View {
        SecureField(name, text: Binding(get: { text.wrappedValue }, set: { text.wrappedValue = String($0.filter { ("0" ... "9").contains($0) }.prefix(8)) }))
            .keyboardType(.numberPad)
    }

    private func read() async { lock = try? await Engine.call("parental_status") }

    private func run(_ command: String, _ args: [String: Any?]) {
        failure = nil
        Task {
            do {
                try await Engine.run(command, args)
                pin = ""
                again = ""
            } catch { failure = error.localizedDescription }
            await read()
        }
    }
}

private struct LockedCategories: View {
    @State private var categories: [LockableCategory] = []
    @State private var find = ""

    var body: some View {
        let several = Set(categories.map(\.source)).count > 1
        SettingsPage("Locked categories") {
            ForEach(categories.filter { find.isEmpty || $0.name.localizedCaseInsensitiveContains(find) }) { c in
                Toggle(isOn: Binding(get: { c.locked }, set: { set(c, $0) })) {
                    VStack(alignment: .leading, spacing: 2) {
                        Text(c.name)
                        Text((kindNames[c.kind] ?? c.kind) + (several ? " · \(c.source)" : "")).font(.footnote).foregroundStyle(.secondary)
                    }
                }
            }
        }
        .searchable(text: $find, prompt: "Find a category")
        .task { await read() }
    }

    private func read() async {
        let all: [LockableCategory] = (try? await Engine.call("parental_categories")) ?? []
        // Locked first, as they are when the page opens; not moved while tapping.
        categories = categories.isEmpty ? all.filter(\.locked) + all.filter { !$0.locked } : categories.compactMap { c in all.first { $0.id == c.id } }
    }

    private func set(_ c: LockableCategory, _ locked: Bool) {
        let change: [String: Any] = ["playlistId": c.playlistId, "kind": c.kind, "sourceId": c.sourceId, "locked": locked]
        Task {
            try? await Engine.run("parental_set_categories", ["changes": [change]])
            await read()
        }
    }
}

/* ---------------------------------------------------------------- groups */

private struct GroupKinds: View {
    @EnvironmentObject private var library: Library
    @State private var groups: [PlaylistGroup] = []
    @State private var changed: Set<String> = []
    @State private var find = ""

    var body: some View {
        SettingsPage("Playlist groups") {
            Section {
                if !changed.isEmpty {
                    Button("Refresh now to apply", systemImage: "arrow.clockwise") {
                        let ids = changed
                        changed = []
                        Task { for id in ids { try? await Engine.run("source_refresh", ["playlistId": id]) } }
                    }
                }
                ForEach(groups.filter { find.isEmpty || $0.name.localizedCaseInsensitiveContains(find) }) { g in
                    Choices(g.name, [("auto", "Automatic"), ("live", "Live TV"), ("movie", "Movies"), ("series", "Series")], g.chosen ?? "auto") { set(g, $0) }
                }
            } footer: {
                Text(groups.isEmpty ? "Only M3U playlists have groups to sort." : "If a group landed in the wrong section, choose what it holds. The choice stays after refreshes.")
            }
        }
        .searchable(text: $find, prompt: "Find a group")
        .task(id: library.revision) { await read() }
    }

    private func read() async { groups = (try? await Engine.call("group_kinds_list")) ?? [] }

    private func set(_ g: PlaylistGroup, _ kind: String) {
        Task {
            try? await Engine.run("group_kind_set", ["playlistId": g.playlistId, "name": g.name, "kind": kind == "auto" ? nil : kind])
            changed.insert(g.playlistId)
            await read()
        }
    }
}

/* ----------------------------------------------------------------- guide */

private struct GuideSettings: View {
    @EnvironmentObject private var library: Library
    @State private var guides: [GuideSource] = []
    @State private var name = ""
    @State private var address = ""
    @State private var failure: String?

    var body: some View {
        SettingsPage("TV guide") {
            ForEach(guides) { guide($0) }
            Section {
                TextField("Name (optional)", text: $name)
                TextField("Address", text: $address, prompt: Text(verbatim: "https://example.com/guide.xml.gz"))
                    .keyboardType(.URL).textInputAutocapitalization(.never).autocorrectionDisabled()
                Button("Add guide") {
                    run("guide_source_add", ["name": name, "url": address.trimmingCharacters(in: .whitespaces)]) {
                        name = ""
                        address = ""
                    }
                }
                .disabled(address.trimmingCharacters(in: .whitespaces).isEmpty)
                if let failure { Text(failure).font(.footnote).foregroundStyle(.orange) }
            } header: { Text("Add a guide") } footer: {
                Text("XMLTV guides by address, next to the ones your sources have. Your source’s login is never sent to them.")
            }
            Section {
                ForEach(library.sources) { source in
                    ForEach(source.playlists) { p in
                        Choices(source.playlists.count > 1 ? "\(source.name) · \(p.name)" : source.name, offsets, String(p.epgOffsetMin)) { v in
                            Task {
                                try? await Engine.run("playlist_set_guide_offset", ["playlistId": p.id, "minutes": Int(v) ?? 0])
                                await library.load()
                            }
                        }
                    }
                }
            } header: { Text("Time correction") } footer: { Text("Shifts a source’s own programme times when they are off by a time zone.") }
            Section { NavigationLink("Channels without a guide", value: Pane.unmatched) }
        }
        .task {
            await read()
            while !Task.isCancelled {
                try? await Task.sleep(nanoseconds: 2_000_000_000)
                if guides.contains(where: { $0.status == "syncing" }) { await read() }
            }
        }
    }

    private func guide(_ g: GuideSource) -> some View {
        Section {
            Toggle(isOn: Binding(get: { g.enabled }, set: { update(g, enabled: $0) })) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(g.name)
                    Text(status(g)).font(.footnote).foregroundStyle(g.status == "error" ? .orange : .secondary)
                }
            }
            Choices("Time correction", offsets, String(g.offsetMin)) { update(g, offset: Int($0)) }
            Button("Refresh now") { run("guide_source_refresh", ["id": g.id]) }.disabled(g.status == "syncing")
            Button("Remove guide", role: .destructive) { run("guide_source_remove", ["id": g.id]) }
        }
    }

    private func status(_ g: GuideSource) -> String {
        switch g.status {
        case "syncing": return "Reading the guide…"
        case "error": return g.error ?? "The last refresh failed"
        case "never": return "Not read yet"
        default: return "\((g.programmes ?? 0).formatted()) programmes, \((g.channels ?? 0).formatted()) channels"
        }
    }

    private func update(_ g: GuideSource, enabled: Bool? = nil, offset: Int? = nil) {
        let patch: [String: Any] = ["name": NSNull(), "enabled": enabled.map { $0 as Any } ?? NSNull(), "offsetMin": offset.map { $0 as Any } ?? NSNull()]
        run("guide_source_update", ["id": g.id, "patch": patch])
    }

    private func run(_ command: String, _ args: [String: Any?], then: @escaping () -> Void = {}) {
        failure = nil
        Task {
            do {
                try await Engine.run(command, args)
                then()
            } catch { failure = error.localizedDescription }
            await read()
        }
    }

    private func read() async { guides = (try? await Engine.call("guide_sources_list")) ?? [] }
}

private struct UnmatchedGuide: View {
    @EnvironmentObject private var library: Library
    @State private var found: UnmatchedChannels?
    @State private var choosing: UnmatchedChannel?

    var body: some View {
        SettingsPage("Channels without a guide") {
            Section {
                ForEach(found?.guideChannels == 0 ? [] : found?.items ?? []) { c in
                    VStack(alignment: .leading, spacing: 8) {
                        Text(c.name)
                        HStack {
                            if let s = c.suggestion { Button("Use \(s.displayName ?? s.epgChannel)") { use(s, for: c) }.buttonStyle(.bordered).lineLimit(1) }
                            Button("Choose…") { choosing = c }.buttonStyle(.borderless)
                        }
                        .font(.footnote)
                    }
                }
            } footer: {
                if let f = found {
                    Text(f.guideChannels == 0 ? "No guide has been read yet. Channels can be matched once one is."
                        : f.total == 0 ? "Every channel is listed in a guide." : "\(f.total.formatted()) channels are not listed in any guide.")
                }
            }
        }
        .task(id: library.revision) { await read() }
        .sheet(item: $choosing) { c in GuideChooser(channel: c) { use($0, for: c) } }
    }

    private func read() async { found = try? await Engine.call("guide_unmatched", ["limit": 200]) }

    private func use(_ entry: GuideChannel, for c: UnmatchedChannel) {
        Task {
            try? await Engine.run("epg_mapping_set", ["channelId": c.channelId, "epgChannel": entry.epgChannel])
            await read()
        }
    }
}

private struct GuideChooser: View {
    let channel: UnmatchedChannel
    let use: (GuideChannel) -> Void
    @Environment(\.dismiss) private var dismiss
    @State private var find = ""
    @State private var found: [GuideChannel] = []

    var body: some View {
        NavigationStack {
            SettingsPage(channel.name) {
                ForEach(found) { g in
                    Button {
                        use(g)
                        dismiss()
                    } label: {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(g.displayName ?? g.epgChannel).foregroundStyle(.primary)
                            Text("\(g.epgChannel) · \(g.guide)").font(.footnote).foregroundStyle(.secondary)
                        }
                    }
                }
            }
            .searchable(text: $find, placement: .navigationBarDrawer(displayMode: .always), prompt: "Find in the guides")
            .toolbar { ToolbarItem(placement: .cancellationAction) { Button("Cancel") { dismiss() } } }
        }
        .task(id: find) {
            try? await Task.sleep(nanoseconds: 250_000_000)
            guard !Task.isCancelled else { return }
            found = (try? await Engine.call("guide_channels_search", ["text": find.isEmpty ? channel.name : find, "limit": 40])) ?? []
        }
    }
}

/* -------------------------------------------------------------- metadata */

private struct MetadataSettings: View {
    @ObservedObject private var prefs = Prefs.shared
    @State private var sources: [MetadataSource] = []
    @State private var hasKey = false
    @State private var key = ""
    @State private var busy = false
    @State private var failure: String?

    var body: some View {
        SettingsPage("Posters and ratings") {
            if let s = prefs.now {
                Section { Switch("Look titles up online", s.onlineMetadata, "onlineMetadata") } footer: {
                    Text("Sends movie and series titles and years to TVmaze and Wikidata, and to TMDB with your key. Never your login, playlist or viewing history.")
                }
            }
            Section {
                if hasKey {
                    Text("Your key is in use").foregroundStyle(.secondary)
                    Button("Remove key", role: .destructive) { run("metadata_tmdb_remove_key", [:]) }
                } else {
                    SecureField("API key", text: $key).textInputAutocapitalization(.never).autocorrectionDisabled()
                    Button(busy ? "Checking…" : "Save key") { run("metadata_tmdb_set_key", ["key": key.trimmingCharacters(in: .whitespacesAndNewlines)]) }
                        .disabled(busy || key.isEmpty)
                    Link("Get a free key", destination: URL(string: "https://www.themoviedb.org/settings/api")!)
                }
                if let failure { Text(failure).font(.footnote).foregroundStyle(.orange) }
            } header: { Text("TMDB") } footer: {
                Text("Kept in this device’s Keychain. This product uses the TMDB API but is not endorsed or certified by TMDB.")
            }
            Section("Where it comes from") {
                ForEach(sources) { s in
                    VStack(alignment: .leading, spacing: 3) {
                        HStack {
                            Text(s.name)
                            Spacer()
                            Text(s.unavailable == nil ? "In use" : "Not in use").font(.footnote).foregroundStyle(s.unavailable == nil ? Color.gold : .secondary)
                        }
                        Text(s.unavailable ?? s.attribution ?? s.license).font(.footnote).foregroundStyle(.secondary)
                        if let page = s.homepage.flatMap(URL.init(string:)) { Link("Website", destination: page).font(.footnote) }
                    }
                }
            }
        }
        .task(id: prefs.now?.onlineMetadata) { await read() }
    }

    private func read() async {
        hasKey = (try? await Engine.call("metadata_tmdb_configured")) ?? false
        sources = (try? await Engine.call("metadata_sources")) ?? []
    }

    private func run(_ command: String, _ args: [String: Any?]) {
        busy = true
        failure = nil
        Task {
            do {
                try await Engine.run(command, args)
                key = ""
            } catch { failure = error.localizedDescription }
            busy = false
            await read()
        }
    }
}

/* --------------------------------------------------------------- storage */

private struct StorageSettings: View {
    @State private var info: StorageInfo?
    @State private var backups: [Backup] = []
    @State private var restoring: Backup?
    @State private var restored = false
    @State private var failure: String?

    var body: some View {
        SettingsPage("Storage") {
            if let i = info {
                Section("Library") {
                    figure("Database", bytesText(i.databaseBytes))
                    figure("Can be freed", bytesText(i.reclaimableBytes))
                    figure("Images", bytesText(i.imageBytes))
                    figure("Channels", i.channels.formatted())
                    figure("Movies", i.movies.formatted())
                    figure("Series and episodes", "\(i.series.formatted()) · \(i.episodes.formatted())")
                    figure("Guide programmes", i.programs.formatted())
                }
            }
            Section("Maintenance") {
                ActionRow(name: "Clear cached details", note: "Plots and episode lists, fetched again when needed.") {
                    try await done(removed("storage_clear_cache", [:], "entries"))
                }
                ActionRow(name: "Clear cached images", note: "Posters and logos, downloaded again when shown.") {
                    try await done(removed("storage_clear_images", [:], "images"))
                }
                ActionRow(name: "Compact the database", note: "Gives unused space back.") {
                    try await Engine.run("storage_compact")
                    return try await done("Done")
                }
                ActionRow(name: "Rebuild the search index", note: "If search misses things you know are there.") {
                    try await Engine.run("search_rebuild")
                    return "Rebuilt"
                }
            }
            Section {
                ActionRow(name: "Back up now") {
                    let b: Backup = try await Engine.call("backup_create")
                    return try await done("Saved, \(bytesText(b.bytes))")
                }
                ForEach(backups) { b in
                    Button { restoring = b } label: {
                        VStack(alignment: .leading, spacing: 2) {
                            Text(Date(timeIntervalSince1970: b.createdAt), format: .dateTime.day().month().year().hour().minute()).foregroundStyle(.primary)
                            Text((b.beforeRestore ? "Before a restore · " : "") + bytesText(b.bytes)).font(.footnote).foregroundStyle(.secondary)
                        }
                    }
                    .swipeActions {
                        Button("Delete", role: .destructive) {
                            Task {
                                try? await Engine.run("backup_delete", ["name": b.name])
                                await read()
                            }
                        }
                    }
                }
                if let failure { Text(failure).font(.footnote).foregroundStyle(.orange) }
            } header: { Text("Backups") } footer: {
                Text("Sources, favourites, progress, history and settings. Passwords stay in the Keychain. Tap a backup to restore it, swipe to delete it.")
            }
        }
        .task { await read() }
        .confirmationDialog("Restore this backup?", isPresented: Binding(get: { restoring != nil }, set: { if !$0 { restoring = nil } }),
                            titleVisibility: .visible, presenting: restoring) { b in
            Button("Restore") {
                Task {
                    do {
                        try await Engine.run("backup_restore", ["name": b.name])
                        restored = true
                    } catch { failure = error.localizedDescription }
                }
            }
        } message: { _ in Text("It replaces your library. The library you have now is kept as a backup.") }
        .alert("Open TUNR again", isPresented: $restored) { Button("OK") {} } message: {
            Text("Close TUNR from the app switcher and open it again to finish the restore.")
        }
    }

    private func figure(_ name: String, _ value: String) -> some View { LabeledContent(name) { Text(value).monospacedDigit() } }

    private func done(_ text: String) async throws -> String {
        await read()
        return text
    }

    private func read() async {
        info = try? await Engine.call("storage_info")
        backups = (try? await Engine.call("backup_list")) ?? []
    }
}

/* ----------------------------------------------------------------- about */

private struct AboutSettings: View {
    @State private var d: Diagnostics?

    var body: some View {
        SettingsPage("About") {
            Section {
                LabeledContent("Version", value: Bundle.main.infoDictionary?["CFBundleShortVersionString"] as? String ?? "")
                LabeledContent("Build", value: Bundle.main.infoDictionary?["CFBundleVersion"] as? String ?? "")
                if let d {
                    LabeledContent("Video engine", value: d.playback.available ? "mpv \(d.playback.clientApi ?? "")" : d.playback.error ?? "Not loaded")
                    LabeledContent("Library format", value: "\(d.schemaVersion)")
                    LabeledContent("SQLite", value: d.sqliteVersion)
                }
            }
            Section {
                NavigationLink("Licences and notices", value: Pane.licences)
                Link("mpv", destination: URL(string: "https://mpv.io/")!)
                Link("FFmpeg", destination: URL(string: "https://ffmpeg.org/legal.html")!)
            } header: { Text("Open-source software") } footer: {
                Text("TUNR’s video engine is mpv and FFmpeg, used under the GNU Lesser General Public License 2.1.")
            }
            Section("Data") {
                Text("Series data and images from TVmaze, CC BY-SA 4.0.")
                Text("Identification data from Wikidata, CC0.")
                Text("With your own key: this product uses the TMDB API but is not endorsed or certified by TMDB.")
            }
            .font(.footnote)
        }
        .task { d = try? await Engine.call("diagnostics_get") }
    }
}

private struct Licences: View {
    private var files: [URL] {
        ["md", "txt", "patch"].flatMap { Bundle.main.urls(forResourcesWithExtension: $0, subdirectory: "licenses") ?? [] }
    }

    var body: some View {
        SettingsPage("Licences") {
            ForEach(files, id: \.self) { NavigationLink($0.deletingPathExtension().lastPathComponent, value: Pane.licence($0)) }
        }
    }
}
