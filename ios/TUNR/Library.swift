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
    /// How reading each source's guide goes, and a count that goes up once one is read.
    @Published private(set) var guides: [String: GuideProgress] = [:]
    @Published private(set) var guideRevision = 0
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
        case "sources://guide":
            guard let p = try? JSONDecoder().decode(GuideProgress.self, from: event.json) else { return }
            guides[p.playlistId] = p
            if !p.running { guideRevision += 1 }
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

    /// Reads every guide again: those of the sources, and those added.
    func refreshGuides() async {
        for p in sources.filter(\.enabled).flatMap(\.playlists) { try? await Engine.run("guide_refresh", ["playlistId": p.id]) }
        guard let added: [GuideSource] = try? await Engine.call("guide_sources_list"), !added.isEmpty else { return }
        for g in added where g.enabled { try? await Engine.run("guide_source_refresh", ["id": g.id]) }
        // These do not say when they are read.
        for _ in 0 ..< 150 {
            try? await Task.sleep(nanoseconds: 2_000_000_000)
            guard let now: [GuideSource] = try? await Engine.call("guide_sources_list") else { break }
            if !now.contains(where: { $0.status == "syncing" }) { break }
        }
        guideRevision += 1
    }

    func remove(_ source: Source) async {
        guard (try? await Engine.run("provider_remove", ["id": source.id])) != nil else { return }
        if let file = source.config["path"] as? String { PlaylistFile.remove(file) }
        for p in source.playlists { imports[p.id] = nil; guides[p.id] = nil }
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
