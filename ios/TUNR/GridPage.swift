import SwiftUI

/// Movies or Series: posters, with the categories at the left.
struct GridPage: View {
    let kind: Title.Kind
    @EnvironmentObject private var library: Library
    @StateObject private var movies = Pager<Movie>("library_movies")
    @StateObject private var series = Pager<Series>("library_series")
    @ObservedObject private var menu = SideMenu.shared
    @Environment(\.horizontalSizeClass) private var width
    @State private var path = NavigationPath()
    @State private var search = ""
    @StateObject private var scrolled = Scrolled()

    private var tab: Tab { kind == .movie ? .movies : .series }
    private var choice: Choice { menu.choice(tab) }

    private struct Wanted: Equatable {
        let choice: Choice
        let search: String
        let revision: Int
    }

    private var titles: [Title] { kind == .movie ? movies.items.map(\.asTitle) : series.items.map(\.asTitle) }
    private var loading: Bool { kind == .movie ? movies.loading : series.loading }
    private var name: String { kind == .movie ? "Movies" : "Series" }

    private var prompt: String { "Search \(name.lowercased())" }

    var body: some View {
        NavigationStack(path: $path) {
            grid
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .overlay(alignment: .top) { PageTop(text: $search, prompt: prompt, scrolled: scrolled) { EmptyView() } }
                .bareTop(scrolled)
                .menuButton()
                .background(Color.ground)
                .navigationTitle(scrolled.down ? "" : choice.name ?? (choice == .favorites ? "Favourites" : name))
                .navigationBarTitleDisplayMode(.inline)
                .navigationDestination(for: Title.self) { TitlePage(title: $0) }
        }
        .miniPlayer(on: tab, search: scrolled.low && path.isEmpty) { SearchBelow(text: $search, prompt: prompt, scrolled: scrolled) }
        .onChange(of: choice) { _ in path = NavigationPath() }
        #if DEBUG
        .onReceive(NotificationCenter.default.publisher(for: Trial.openTitle)) { note in
            if let t = note.object as? Title, t.kind == kind { path.append(t) }
        }
        #endif
        .task(id: Wanted(choice: choice, search: search, revision: library.revision)) {
            if !search.isEmpty { try? await Task.sleep(nanoseconds: 250_000_000) }
            guard !Task.isCancelled else { return }
            if kind == .movie {
                await movies.start(category: choice.name, search: search, favorites: choice == .favorites, sort: "recent")
            } else {
                await series.start(category: choice.name, search: search, favorites: choice == .favorites, sort: "recent")
            }
        }
    }

    @ViewBuilder private var grid: some View {
        let titles = titles
        if titles.isEmpty {
            Group {
                if loading { ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity) } else { NothingHere(what: name.lowercased()) }
            }
            .padding(.top, SearchPlace.room)
            .onAppear { scrolled.top() }
        } else {
            ScrollView {
                LazyVGrid(columns: [width == .regular ? GridItem(.adaptive(minimum: 148, maximum: 148), spacing: 16) : GridItem(.adaptive(minimum: 106, maximum: 180), spacing: 14)],
                          alignment: .leading, spacing: 18) {
                    ForEach(titles) { title in
                        NavigationLink(value: title) { Poster(title: title) }
                            .buttonStyle(.plain)
                            .task {
                                guard title.id == titles.last?.id else { return }
                                if kind == .movie { await movies.more() } else { await series.more() }
                            }
                    }
                }
                .padding(.horizontal, 16).padding(.vertical, SearchPlace.room)
                .background(ScrollProbe(scrolled: scrolled))
            }
            .scrollDismissesKeyboard(.immediately)
            // The menu beside them moves the posters, and never resizes or animates them.
            .transaction { $0.animation = nil }
            .id(kind == .movie ? movies.list : series.list)
        }
    }
}
