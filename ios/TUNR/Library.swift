import Combine
import SwiftUI

/// The sources, what is in them, and how their imports are going.
@MainActor final class Library: ObservableObject {
    static let shared = Library()

    @Published private(set) var sources: [Source] = []
    @Published private(set) var loaded = false
    /// There was no source: the page that adds one shows, until it is imported.
    @Published var welcoming = false
    @Published private(set) var imports: [String: ImportProgress] = [:]
    /// Goes up when the library's content changed, so pages read it again.
    @Published private(set) var revision = 0
    private var listening: AnyCancellable?

    private init() {
        listening = Engine.events.sink { [weak self] event in
            MainActor.assumeIsolated { self?.received(event) }
        }
    }

    private func received(_ event: Engine.Event) {
        switch event.name {
        case "sources://progress":
            guard let p = try? JSONDecoder().decode(ImportProgress.self, from: event.json) else { return }
            let before = imports[p.playlistId]
            imports[p.playlistId] = p
            if !p.running, before?.running != false {
                revision += 1
                Task { await load() }
            }
        case "catalog://changed", "parental://changed":
            revision += 1
        default:
            break
        }
    }

    func load() async {
        if let s: [Source] = try? await Engine.call("providers_list") {
            sources = s
            if s.isEmpty { welcoming = true }
        }
        loaded = true
    }

    /// Adds a source and starts reading it.
    @discardableResult
    func add(kind: String, name: String, config: [String: Any] = [:], secret: [String: Any]?) async throws -> Source {
        let input: [String: Any] = ["kind": kind, "name": name, "config": config, "secret": secret ?? NSNull()]
        let source: Source = try await Engine.call("provider_create", ["input": input])
        await load()
        return source
    }

    /// Changes a source and reads it again. No secret keeps the one it has.
    func change(_ source: Source, name: String, config: [String: Any], secret: [String: Any]?) async throws {
        let input: [String: Any] = ["kind": source.kind, "name": name, "config": config, "secret": secret ?? NSNull()]
        try await Engine.run("provider_update", ["id": source.id, "input": input])
        if let old = source.config["path"] as? String, old != config["path"] as? String { PlaylistFile.remove(old) }
        await load()
        await refresh(source)
    }

    func turn(_ source: Source, on: Bool) async {
        try? await Engine.run("provider_set_enabled", ["id": source.id, "enabled": on])
        await load()
        revision += 1
    }

    func progress(of source: Source) -> ImportProgress? { source.playlists.compactMap { imports[$0.id] }.first }

    func cancel(_ source: Source) async {
        for p in source.playlists { try? await Engine.run("source_cancel", ["playlistId": p.id]) }
    }

    func refresh(_ source: Source) async {
        for p in source.playlists { try? await Engine.run("source_refresh", ["playlistId": p.id]) }
    }

    func remove(_ source: Source) async {
        guard (try? await Engine.run("provider_remove", ["id": source.id])) != nil else { return }
        if let file = source.config["path"] as? String { PlaylistFile.remove(file) }
        for p in source.playlists { imports[p.id] = nil }
        await load()
        revision += 1
    }
}

/// A long list read a page at a time as it is scrolled.
@MainActor final class Pager<Item: Decodable>: ObservableObject {
    @Published var items: [Item] = []
    @Published private(set) var loading = false
    @Published private(set) var failure: String?
    /// Goes up with each other list, which starts at its top.
    @Published private(set) var list = 0
    private let command: String
    private var query: [String: Any] = [:]
    private var cursor: String?
    private var turn = 0
    private var shown = ""

    init(_ command: String) { self.command = command }

    func start(category: String?, search: String, favorites: Bool, sort: String) async {
        turn += 1
        query = ["favoritesOnly": favorites, "sort": sort, "limit": 60]
        if let category { query["category"] = category }
        if !search.isEmpty { query["search"] = search }
        cursor = nil
        let name = "\(category ?? "")|\(search)|\(favorites)"
        await read(first: true, other: name != shown)
        shown = name
    }

    func more() async {
        guard cursor != nil, !loading else { return }
        await read(first: false)
    }

    private func read(first: Bool, other: Bool = false) async {
        let mine = turn
        loading = true
        defer { if mine == turn { loading = false } }
        var q = query
        if !first, let cursor { q["cursor"] = cursor }
        do {
            let page: Page<Item> = try await Engine.call(command, ["query": q])
            guard mine == turn else { return }
            if other { list += 1 }
            items = first ? page.items : items + page.items
            cursor = page.nextCursor
            failure = nil
        } catch {
            guard mine == turn else { return }
            if first { items = [] }
            failure = error.localizedDescription
        }
    }
}

/// What a page shows: a category, the favourites, or everything.
enum Choice: Equatable {
    case all, favorites
    case category(String)

    var name: String? { if case .category(let n) = self { return n } else { return nil } }
}

/// A page with its categories in a glass panel that slides over it from the left.
///
/// The page is never resized or animated by the panel: laying the posters out
/// again on every frame is what made them jump about and the menu stutter.
struct Categories<Content: View>: View {
    let kind: String
    let all: String
    @Binding var choice: Choice
    @ViewBuilder let content: Content

    @EnvironmentObject private var library: Library
    @EnvironmentObject private var look: Look
    @State private var categories: [Category] = []
    @State private var find = ""
    @State private var open = false
    /// Tapped, and shown once the panel has gone.
    @State private var picked: Choice?

    var body: some View {
        content
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .overlay {
                ZStack(alignment: .leading) {
                    if open {
                        Color.black.opacity(0.4).ignoresSafeArea().transition(.opacity)
                            .onTapGesture { open = false }
                            .accessibilityLabel("Close categories").accessibilityAddTraits(.isButton)
                        panel.frame(width: 300).padding(.leading, 10).padding(.bottom, 10)
                            .transition(.move(edge: .leading))
                    }
                }
                .frame(maxWidth: .infinity, maxHeight: .infinity, alignment: .leading)
                .animation(look.motion, value: open)
            }
            .toolbar {
                // Only one such button at a time: the panel has its own.
                if !open {
                    ToolbarItem(placement: .topBarLeading) { Button("Categories", systemImage: "sidebar.left") { open = true } }
                }
            }
            .task(id: library.revision) {
                categories = (try? await Engine.call("library_categories", ["kind": kind])) ?? []
            }
            #if DEBUG
            .onReceive(NotificationCenter.default.publisher(for: Trial.openCategories)) { if $0.object as? String == kind { open.toggle() } }
            #endif
    }

    private func pick(_ value: Choice) {
        picked = value
        open = false
        Task {
            // Not both at once: the panel leaves smoothly, then the page changes.
            try? await Task.sleep(nanoseconds: 300_000_000)
            guard picked == value else { return }
            choice = value
            picked = nil
        }
    }

    private var shown: [Category] {
        find.isEmpty ? categories : categories.filter { $0.name.localizedCaseInsensitiveContains(find) }
    }

    private var panel: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text("Categories").font(.headline)
                Spacer()
                Button("Close categories", systemImage: "sidebar.left") { open = false }.labelStyle(.iconOnly).frame(width: 44, height: 44)
            }
            .padding(.leading, 18).padding(.trailing, 6).padding(.top, 6)
            if categories.count > 10 {
                TextField("Find a category", text: $find)
                    .autocorrectionDisabled()
                    .padding(.horizontal, 14).frame(height: 40)
                    .background(Color.primary.opacity(0.08), in: Capsule())
                    .padding(.horizontal, 12)
            }
            ScrollView {
                LazyVStack(spacing: 2) {
                    if find.isEmpty {
                        row(all, nil, .all)
                        row("Favourites", nil, .favorites)
                    }
                    ForEach(shown) { row($0.name, $0.items, .category($0.name)) }
                }
                .padding(.horizontal, 8).padding(.bottom, 12)
            }
        }
        .clipShape(RoundedRectangle(cornerRadius: 28, style: .continuous))
        .glass(in: RoundedRectangle(cornerRadius: 28, style: .continuous))
    }

    private func row(_ name: String, _ count: Int?, _ value: Choice) -> some View {
        let on = (picked ?? choice) == value
        return Button { pick(value) } label: {
            HStack {
                Text(name).lineLimit(1)
                Spacer()
                if let count { Text(count.formatted()).font(.footnote).foregroundStyle(.secondary) }
            }
            .padding(.horizontal, 12).frame(minHeight: 46)
            .background(on ? Color.gold.opacity(0.28) : .clear, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(on ? .isSelected : [])
    }
}

/// Shown where there is nothing to show, with the reason.
struct NothingHere: View {
    @EnvironmentObject private var library: Library
    let what: String

    var body: some View {
        if let source = library.sources.first(where: { library.progress(of: $0)?.running == true }) {
            ScrollView { ImportCard(source: source).padding(16) }
        } else {
            EmptyNote(icon: "magnifyingglass", title: "Nothing here", text: "No \(what) match.")
        }
    }
}
