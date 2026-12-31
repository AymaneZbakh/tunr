import SwiftUI

/// Movies or Series: posters, with the categories at the left.
struct GridPage: View {
    let kind: Title.Kind
    @EnvironmentObject private var library: Library
    @StateObject private var movies = Pager<Movie>("library_movies")
    @StateObject private var series = Pager<Series>("library_series")
    @State private var choice = Choice.all
    @State private var open = false
    @State private var search = ""

    private struct Wanted: Equatable {
        let choice: Choice
        let search: String
        let revision: Int
    }

    private var titles: [Title] { kind == .movie ? movies.items.map(\.asTitle) : series.items.map(\.asTitle) }
    private var loading: Bool { kind == .movie ? movies.loading : series.loading }
    private var name: String { kind == .movie ? "Movies" : "Series" }

    var body: some View {
        NavigationStack {
            Categories(kind: kind.rawValue, all: "All \(name.lowercased())", choice: $choice, open: $open) { grid }
                .background(Color.ground)
                .navigationTitle(choice.name ?? (choice == .favorites ? "Favourites" : name))
                .navigationBarTitleDisplayMode(.inline)
                .toolbar {
                    ToolbarItem(placement: .topBarLeading) {
                        Button("Categories", systemImage: "line.3.horizontal") { withAnimation(.snappy) { open.toggle() } }
                    }
                }
                .searchable(text: $search, prompt: "Search \(name.lowercased())")
                .navigationDestination(for: Title.self) { TitlePage(title: $0) }
                .miniPlayer(on: kind == .movie ? .movies : .series)
        }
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
            if loading { ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity) } else { NothingHere(what: name.lowercased()) }
        } else {
            ScrollView {
                LazyVGrid(columns: [GridItem(.adaptive(minimum: 106, maximum: 180), spacing: 14)], spacing: 18) {
                    ForEach(titles) { title in
                        NavigationLink(value: title) { Poster(title: title) }
                            .buttonStyle(.plain)
                            .task {
                                guard title.id == titles.last?.id else { return }
                                if kind == .movie { await movies.more() } else { await series.more() }
                            }
                    }
                }
                .padding(16)
            }
        }
    }
}
