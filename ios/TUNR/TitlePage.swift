import SwiftUI

/// A film or a series: its picture, what it is about, and Play or its episodes.
struct TitlePage: View {
    let title: Title
    @EnvironmentObject private var player: Player
    @State private var movie: MoviePage?
    @State private var series: SeriesPage?
    @State private var season: Int?
    @State private var version: Int?
    @State private var favorite = false
    @State private var loadingEpisodes = false
    @State private var failure: String?

    private var backdrop: String? { movie?.backdrop ?? series?.backdrop ?? title.backdrop }
    private var poster: String? { movie?.metadata.posterLarge ?? series?.metadata.posterLarge ?? movie?.poster ?? series?.poster ?? title.poster }
    private var overview: String? { movie?.metadata.overview ?? series?.metadata.overview ?? movie?.overview ?? series?.overview ?? title.overview }
    private var facts: String {
        let genres = (movie?.genres ?? series?.genres ?? []).prefix(3)
        let year = (movie?.year ?? series?.year ?? title.year).map(String.init)
        return ([year, movie?.runtimeMin.map { "\($0) min" }].compactMap { $0 } + genres).joined(separator: " · ")
    }

    var body: some View {
        ScrollView {
            VStack(alignment: .leading, spacing: 18) {
                Color.primary.opacity(0.05)
                    .frame(height: 300)
                    .overlay { Artwork(url: backdrop ?? poster, width: 500) }
                    .clipped()
                    .overlay { LinearGradient(colors: [.clear, .ground], startPoint: .center, endPoint: .bottom) }
                VStack(alignment: .leading, spacing: 18) {
                    VStack(alignment: .leading, spacing: 6) {
                        Text(title.title).font(.largeTitle.bold())
                        if !facts.isEmpty { Text(facts).font(.subheadline).foregroundStyle(.secondary) }
                    }
                    if title.kind == .movie { movieActions } else { favoriteButton }
                    if let failure { Text(failure).foregroundStyle(.orange) }
                    if let overview, !overview.isEmpty { Text(overview).font(.body).foregroundStyle(Color.primary.opacity(0.85)) }
                    if let cast = movie?.cast ?? series?.cast, !cast.isEmpty {
                        Text("With \(cast.prefix(5).joined(separator: ", "))").font(.footnote).foregroundStyle(.secondary)
                    }
                    if title.kind == .series { episodes }
                }
                .padding(.horizontal, 20)
            }
            .padding(.bottom, 24)
        }
        .ignoresSafeArea(edges: .top)
        .background(Color.ground)
        .navigationBarTitleDisplayMode(.inline)
        .task { await load() }
    }

    @ViewBuilder private var movieActions: some View {
        let resume = movie?.resume
        HStack(spacing: 12) {
            Button {
                player.play(.movie(title), version: version)
            } label: {
                Label(resume == nil ? "Play" : "Resume", systemImage: "play.fill").frame(maxWidth: .infinity)
            }
            .mainButton()
            favoriteButton
        }
        HStack(spacing: 12) {
            if resume != nil {
                Button("From the start", systemImage: "arrow.counterclockwise") { player.play(.movie(title), version: version, fromStart: true) }
                    .sideButton()
            }
            if let versions = movie?.versions, versions.count > 1 {
                Menu {
                    Picker("Version", selection: $version) {
                        Text("Best version").tag(Int?.none)
                        ForEach(versions) { Text($0.label).tag(Int?.some($0.id)) }
                    }
                } label: {
                    Label(versions.first { $0.id == version }?.label ?? "Version", systemImage: "square.stack")
                }
                .sideButton()
            }
        }
    }

    private var favoriteButton: some View {
        Button(favorite ? "Remove from favourites" : "Add to favourites", systemImage: favorite ? "heart.fill" : "heart") {
            Task {
                if let on: Bool = try? await Engine.call("favorite_toggle", ["target": ["kind": title.kind.rawValue, "id": title.id]]) { favorite = on }
            }
        }
        .labelStyle(.iconOnly)
        .sideButton()
    }

    @ViewBuilder private var episodes: some View {
        let seasons = series?.seasons.filter { !$0.episodes.isEmpty } ?? []
        if seasons.isEmpty {
            if loadingEpisodes { ProgressView().frame(maxWidth: .infinity) } else if series != nil {
                Text("No episodes are listed for this series.").foregroundStyle(.secondary)
            }
        } else {
            let current = seasons.first { $0.id == season } ?? seasons[0]
            if seasons.count > 1 {
                Menu {
                    Picker("Season", selection: Binding(get: { current.id }, set: { season = $0 })) {
                        ForEach(seasons) { Text($0.label).tag($0.id) }
                    }
                } label: {
                    Label(current.label, systemImage: "chevron.down")
                }
                .sideButton()
            } else {
                Text(current.label).font(.title3.bold())
            }
            LazyVStack(spacing: 14) {
                ForEach(current.episodes) { episode in
                    Button {
                        player.play(.episode(episode, of: title, season: current.number))
                    } label: { row(episode) }
                    .buttonStyle(.plain)
                }
            }
        }
    }

    private func row(_ e: Episode) -> some View {
        HStack(alignment: .top, spacing: 14) {
            RoundedRectangle(cornerRadius: 12, style: .continuous).fill(Color.primary.opacity(0.07))
                .frame(width: 124, height: 70)
                .overlay { Artwork(url: e.still, width: 124) }
                .overlay { Image(systemName: "play.fill").foregroundStyle(.white).shadow(radius: 4) }
                .overlay(alignment: .bottom) { if let p = e.progress, p > 0.01 { ProgressView(value: min(p, 1)).padding(5) } }
                .clipShape(RoundedRectangle(cornerRadius: 12, style: .continuous))
            VStack(alignment: .leading, spacing: 3) {
                Text("\(e.number). \(e.title)").font(.subheadline.weight(.medium)).lineLimit(2)
                if let o = e.overview, !o.isEmpty { Text(o).font(.caption).foregroundStyle(.secondary).lineLimit(2) }
            }
            Spacer(minLength: 0)
        }
        .contentShape(Rectangle())
    }

    private func load() async {
        await read()
        // Details some sources only give one title at a time.
        if title.kind == .movie {
            if (try? await Engine.call("movie_load_info", ["id": title.id]) as Bool) == true { await read() }
        } else {
            loadingEpisodes = true
            do {
                try await Engine.run("series_load_episodes", ["id": title.id])
                await read()
            } catch {
                if series?.seasons.isEmpty != false { failure = error.localizedDescription }
            }
            loadingEpisodes = false
        }
    }

    private func read() async {
        do {
            if title.kind == .movie {
                let page: MoviePage = try await Engine.call("library_movie_page", ["id": title.id])
                movie = page
                favorite = page.favorite
            } else {
                let page: SeriesPage = try await Engine.call("library_series_page", ["id": title.id])
                series = page
                favorite = page.favorite
            }
        } catch {
            failure = error.localizedDescription
        }
    }
}
