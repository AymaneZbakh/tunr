import Combine
import SwiftUI

/// The sources, what is in them, and how their imports are going.
@MainActor final class Library: ObservableObject {
    static let shared = Library()

    @Published private(set) var sources: [Source] = []
    @Published private(set) var loaded = false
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
        case "catalog://changed":
            revision += 1
        default:
            break
        }
    }

    func load() async {
        if let s: [Source] = try? await Engine.call("providers_list") { sources = s }
        loaded = true
    }

    func add(kind: String, name: String, server: String?, username: String?, secret: [String: Any]) async throws {
        let config: [String: Any] = ["server": server ?? NSNull(), "username": username ?? NSNull()]
        let input: [String: Any] = ["kind": kind, "name": name, "config": config, "secret": secret]
        try await Engine.run("provider_create", ["input": input])
        await load()
    }

    func refresh(_ source: Source) async {
        for p in source.playlists { try? await Engine.run("source_refresh", ["playlistId": p.id]) }
    }

    func remove(_ source: Source) async {
        try? await Engine.run("provider_remove", ["id": source.id])
        await load()
        revision += 1
    }
}

/// A long list read a page at a time as it is scrolled.
@MainActor final class Pager<Item: Decodable>: ObservableObject {
    @Published var items: [Item] = []
    @Published private(set) var loading = false
    @Published private(set) var failure: String?
    private let command: String
    private var query: [String: Any] = [:]
    private var cursor: String?
    private var turn = 0

    init(_ command: String) { self.command = command }

    func start(category: String?, search: String, favorites: Bool, sort: String) async {
        turn += 1
        query = ["favoritesOnly": favorites, "sort": sort, "limit": 60]
        if let category { query["category"] = category }
        if !search.isEmpty { query["search"] = search }
        cursor = nil
        await read(first: true)
    }

    func more() async {
        guard cursor != nil, !loading else { return }
        await read(first: false)
    }

    private func read(first: Bool) async {
        let mine = turn
        loading = true
        defer { if mine == turn { loading = false } }
        var q = query
        if !first, let cursor { q["cursor"] = cursor }
        do {
            let page: Page<Item> = try await Engine.call(command, ["query": q])
            guard mine == turn else { return }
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

/// A page with its categories in a glass panel that slides in from the left.
struct Categories<Content: View>: View {
    let kind: String
    let all: String
    @Binding var choice: Choice
    @Binding var open: Bool
    @ViewBuilder let content: Content

    @EnvironmentObject private var library: Library
    @Environment(\.horizontalSizeClass) private var width
    @State private var categories: [Category] = []
    @State private var find = ""

    var body: some View {
        Group {
            if width == .regular {
                HStack(spacing: 0) {
                    if open { panel.frame(width: 300).padding([.leading, .bottom], 12).transition(.move(edge: .leading)) }
                    content.frame(maxWidth: .infinity)
                }
            } else {
                ZStack(alignment: .leading) {
                    content
                    if open {
                        Color.black.opacity(0.35).ignoresSafeArea().onTapGesture { close() }
                            .accessibilityLabel("Close categories").accessibilityAddTraits(.isButton)
                        panel.frame(width: 300).padding(.leading, 10).padding(.bottom, 10)
                            .gesture(DragGesture().onEnded { if $0.translation.width < -50 { close() } })
                            .transition(.move(edge: .leading).combined(with: .opacity))
                    }
                }
            }
        }
        .task(id: library.revision) {
            categories = (try? await Engine.call("library_categories", ["kind": kind])) ?? []
        }
    }

    private func close() { withAnimation(.snappy) { open = false } }

    private var shown: [Category] {
        find.isEmpty ? categories : categories.filter { $0.name.localizedCaseInsensitiveContains(find) }
    }

    private var panel: some View {
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Text("Categories").font(.headline)
                Spacer()
                Button("Close", systemImage: "sidebar.left", action: close).labelStyle(.iconOnly).frame(width: 44, height: 44)
            }
            .padding(.leading, 18).padding(.trailing, 6).padding(.top, 6)
            if categories.count > 10 {
                TextField("Find a category", text: $find)
                    .autocorrectionDisabled()
                    .padding(.horizontal, 14).frame(height: 40)
                    .background(.white.opacity(0.08), in: Capsule())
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
        Button {
            choice = value
            if width != .regular { close() }
        } label: {
            HStack {
                Text(name).lineLimit(1)
                Spacer()
                if let count { Text(count.formatted()).font(.footnote).foregroundStyle(.secondary) }
            }
            .padding(.horizontal, 12).frame(minHeight: 46)
            .background(choice == value ? Color.gold.opacity(0.28) : .clear, in: RoundedRectangle(cornerRadius: 14, style: .continuous))
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(choice == value ? .isSelected : [])
    }
}

/// Shown where there is nothing to show, with the reason.
struct NothingHere: View {
    @EnvironmentObject private var library: Library
    @EnvironmentObject private var player: Player
    let what: String

    var body: some View {
        if library.loaded, library.sources.isEmpty {
            VStack(spacing: 16) {
                Image(systemName: "tv").font(.system(size: 44)).foregroundStyle(.secondary)
                Text("Add your playlist").font(.title3.bold())
                Text("Your channels, movies and series appear here once a source is added.")
                    .foregroundStyle(.secondary).multilineTextAlignment(.center)
                Button("Add a source") {
                    player.tab = .settings
                    player.addingSource = true
                }
                .mainButton()
            }
            .padding(32).frame(maxWidth: .infinity, maxHeight: .infinity)
        } else if library.imports.values.contains(where: \.running) {
            VStack(spacing: 14) {
                ProgressView()
                Text("Your library is being imported").foregroundStyle(.secondary)
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
        } else {
            EmptyNote(icon: "magnifyingglass", title: "Nothing here", text: "No \(what) match.")
        }
    }
}
