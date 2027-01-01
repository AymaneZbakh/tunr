import SwiftUI

struct HomeView: View {
    @EnvironmentObject private var library: Library
    @EnvironmentObject private var player: Player
    @State private var home: HomeContent?
    /// Some of the library, for sources that do not say when a title was added.
    @State private var movies: [Title] = []
    @State private var series: [Title] = []

    private var empty: Bool {
        guard let h = home else { return true }
        return h.featured.isEmpty && h.recentMovies.isEmpty && h.recentSeries.isEmpty && h.continueMovies.isEmpty && h.continueSeries.isEmpty
            && movies.isEmpty && series.isEmpty
    }

    var body: some View {
        NavigationStack {
            VStack(alignment: .leading, spacing: 0) {
                HStack {
                    Wordmark(height: 27).accessibilityAddTraits(.isHeader)
                    Spacer()
                    NavigationLink(value: Pane.downloads) {
                        Image(systemName: "arrow.down.circle").font(.title3).foregroundStyle(Color.gold).frame(width: 44, height: 44).glass(in: Circle()).contentShape(Circle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("Downloads")
                }
                .padding(.horizontal, 16).padding(.top, 4).padding(.bottom, 14)
                if let h = home, !empty {
                    ScrollView {
                        VStack(alignment: .leading, spacing: 28) {
                            if !h.featured.isEmpty { featured(h.featured) }
                            row("Continue watching", h.continueMovies + h.continueSeries)
                            if let top = h.top { row(top.title, top.items, credit: top.attribution) }
                            row("New movies", h.recentMovies)
                            row("New series", h.recentSeries)
                            row("Movies", titles: movies)
                            row("Series", titles: series)
                            if let r = h.recommended { row(r.title, r.items, credit: r.attribution) }
                        }
                        .padding(.bottom, 24)
                    }
                } else if home == nil {
                    ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity)
                } else {
                    NothingHere(what: "movies or series")
                }
            }
            .background(Color.ground)
            .navigationTitle("Home")
            .toolbar(.hidden, for: .navigationBar)
            .navigationDestination(for: Title.self) { TitlePage(title: $0) }
            .navigationDestination(for: Pane.self) { _ in DownloadsPage() }
        }
        .miniPlayer(on: .home)
        .task(id: "\(library.revision) \(player.now == nil)") {
            guard let h: HomeContent = try? await Engine.call("home_view") else { return }
            let query: [String: Any] = ["query": ["limit": 20]]
            if h.recentMovies.isEmpty, let p: Page<Movie> = try? await Engine.call("library_movies", query) { movies = p.items.map(\.asTitle) } else { movies = [] }
            if h.recentSeries.isEmpty, let p: Page<Series> = try? await Engine.call("library_series", query) { series = p.items.map(\.asTitle) } else { series = [] }
            home = h
        }
    }

    private func featured(_ items: [DiscoverItem]) -> some View {
        TabView {
            ForEach(items.prefix(6), id: \.id) { item in
                NavigationLink(value: item.asTitle) {
                    Color.primary.opacity(0.06)
                        .overlay { Artwork(url: item.backdrop ?? item.poster, width: 500) }
                        .overlay { LinearGradient(colors: [.clear, .black.opacity(0.8)], startPoint: .center, endPoint: .bottom) }
                        .overlay(alignment: .bottomLeading) {
                            Text(item.title).font(.title2.bold()).foregroundStyle(.white).lineLimit(2).padding(20).padding(.bottom, 22)
                        }
                        .clipShape(RoundedRectangle(cornerRadius: 24, style: .continuous))
                        .padding(.horizontal, 16)
                }
                .buttonStyle(.plain)
            }
        }
        .tabViewStyle(.page)
        .frame(height: 250)
    }

    private func row(_ name: String, _ items: [DiscoverItem], credit: String? = nil) -> some View {
        row(name, titles: items.map(\.asTitle), credit: credit)
    }

    @ViewBuilder private func row(_ name: String, titles items: [Title], credit: String? = nil) -> some View {
        if !items.isEmpty {
            VStack(alignment: .leading, spacing: 12) {
                Text(name).font(.title3.bold()).padding(.horizontal, 16)
                ScrollView(.horizontal, showsIndicators: false) {
                    LazyHStack(alignment: .top, spacing: 12) {
                        ForEach(Array(items.enumerated()), id: \.offset) { _, item in
                            NavigationLink(value: item) { Poster(title: item).frame(width: 118) }.buttonStyle(.plain)
                        }
                    }
                    .padding(.horizontal, 16)
                }
                if let credit { Text(credit).font(.caption2).foregroundStyle(.secondary).padding(.horizontal, 16) }
            }
        }
    }
}
