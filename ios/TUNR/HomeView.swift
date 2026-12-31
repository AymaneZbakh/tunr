import SwiftUI

struct HomeView: View {
    @EnvironmentObject private var library: Library
    @EnvironmentObject private var player: Player
    @State private var home: HomeContent?

    private var empty: Bool {
        guard let h = home else { return true }
        return h.featured.isEmpty && h.recentMovies.isEmpty && h.recentSeries.isEmpty && h.continueMovies.isEmpty && h.continueSeries.isEmpty
    }

    var body: some View {
        NavigationStack {
            Group {
                if let h = home, !empty {
                    ScrollView {
                        VStack(alignment: .leading, spacing: 28) {
                            if !h.featured.isEmpty { featured(h.featured) }
                            row("Continue watching", h.continueMovies + h.continueSeries)
                            if let top = h.top { row(top.title, top.items, credit: top.attribution) }
                            row("New movies", h.recentMovies)
                            row("New series", h.recentSeries)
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
            .navigationDestination(for: Title.self) { TitlePage(title: $0) }
            .miniPlayer(on: .home)
        }
        .task(id: "\(library.revision) \(player.now == nil)") {
            if let h: HomeContent = try? await Engine.call("home_view") { home = h }
        }
    }

    private func featured(_ items: [DiscoverItem]) -> some View {
        TabView {
            ForEach(items.prefix(6), id: \.id) { item in
                NavigationLink(value: item.asTitle) {
                    Color.white.opacity(0.06)
                        .overlay { Artwork(url: item.backdrop ?? item.poster, width: 500) }
                        .overlay { LinearGradient(colors: [.clear, .black.opacity(0.8)], startPoint: .center, endPoint: .bottom) }
                        .overlay(alignment: .bottomLeading) {
                            Text(item.title).font(.title2.bold()).lineLimit(2).padding(20).padding(.bottom, 22)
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

    @ViewBuilder private func row(_ name: String, _ items: [DiscoverItem], credit: String? = nil) -> some View {
        if !items.isEmpty {
            VStack(alignment: .leading, spacing: 12) {
                Text(name).font(.title3.bold()).padding(.horizontal, 16)
                ScrollView(.horizontal, showsIndicators: false) {
                    LazyHStack(alignment: .top, spacing: 12) {
                        ForEach(Array(items.enumerated()), id: \.offset) { _, item in
                            NavigationLink(value: item.asTitle) { Poster(title: item.asTitle).frame(width: 118) }.buttonStyle(.plain)
                        }
                    }
                    .padding(.horizontal, 16)
                }
                if let credit { Text(credit).font(.caption2).foregroundStyle(.secondary).padding(.horizontal, 16) }
            }
        }
    }
}
