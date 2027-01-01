import Combine
import SwiftUI

/// Home, in the order of the Windows app (HomePage.tsx): the user's own viewing
/// first, then what is new, then the library by genre. Empty rows are left out.
struct HomeView: View {
    private struct Totals: Decodable { let channels, movies, series: Int }

    @EnvironmentObject private var library: Library
    @EnvironmentObject private var player: Player
    @State private var path = NavigationPath()
    @State private var home: HomeContent?
    @State private var failure: String?
    @State private var totals: Totals?
    @State private var recent: [Channel] = []
    @State private var favorites: [Channel] = []
    @State private var guide: [Int: NowNext] = [:]
    @State private var saved: [Title] = []
    @State private var collections: [TitleSet] = []
    /// Some of the library, for sources that do not say when a title was added.
    @State private var movies: [Title] = []
    @State private var series: [Title] = []
    @State private var because: String?
    @ObservedObject private var prefs = Prefs.shared
    /// The user's TMDB key is there: the only rating service for movies.
    @State private var hasKey = true
    @AppStorage("home-ratings-hidden") private var ratingsHidden = false
    /// Goes up when titles were identified: they have posters and ratings now.
    @State private var identified = 0
    private static let found = Engine.events.filter { $0.name == "metadata://updated" }.debounce(for: .seconds(3), scheduler: DispatchQueue.main)

    private var empty: Bool {
        guard let h = home else { return true }
        return h.featured.isEmpty && h.recentMovies.isEmpty && h.recentSeries.isEmpty && h.continueMovies.isEmpty && h.continueSeries.isEmpty
            && movies.isEmpty && series.isEmpty && recent.isEmpty && (totals?.channels ?? 0) == 0
    }

    var body: some View {
        NavigationStack(path: $path) {
            GeometryReader { place in
                let top = place.safeAreaInsets.top
                if let h = home, !empty {
                    ScrollView {
                        VStack(alignment: .leading, spacing: 32) {
                            if h.featured.isEmpty {
                                brand.padding(.top, top + 6)
                            } else {
                                Hero(items: h.featured, screen: CGSize(width: place.size.width, height: place.size.height + top), top: top, inset: place.safeAreaInsets.leading > 0,
                                     seen: player.tab == .home && !player.expanded && path.isEmpty)
                                    .overlay(alignment: .top) { brand.padding(.top, top + 6) }
                            }
                            rows(h, wide: place.size.width >= 700)
                        }
                        .padding(.bottom, 28)
                    }
                    .ignoresSafeArea(edges: .top)
                    // The clock stays readable over what scrolls under it.
                    .overlay(alignment: .top) {
                        LinearGradient(colors: [.ground.opacity(0.85), .ground.opacity(0)], startPoint: .top, endPoint: .bottom)
                            .frame(height: top + 8).ignoresSafeArea(edges: .top).allowsHitTesting(false)
                    }
                } else {
                    VStack(spacing: 0) {
                        brand.padding(.top, 6)
                        if let failure {
                            EmptyNote(icon: "exclamationmark.triangle", title: "Home could not load", text: failure)
                            Button("Try again") { Task { await read() } }.sideButton().padding(.bottom, 40)
                        } else if home == nil {
                            ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity)
                        } else {
                            NothingHere(what: "movies or series")
                        }
                    }
                }
            }
            .background(Color.ground)
            .navigationTitle("Home")
            .toolbar(.hidden, for: .navigationBar)
            .navigationDestination(for: Title.self) { TitlePage(title: $0) }
            .navigationDestination(for: TitleSet.self) { SetPage(set: $0) }
            .navigationDestination(for: Pane.self) { _ in DownloadsPage() }
        }
        .miniPlayer(on: .home)
        .task(id: "\(library.revision) \(player.now == nil) \(identified) \(prefs.now?.onlineMetadata == true)") { await read() }
        .onReceive(Self.found) { _ in identified += 1 }
        #if DEBUG
        .onReceive(NotificationCenter.default.publisher(for: Trial.madeHome)) { note in
            if let h = note.object as? HomeContent { home = h }
            if let s = note.object as? TitleSet { path.append(s) }
            if note.object == nil { path = NavigationPath() }
            if let hidden = note.object as? Bool { ratingsHidden = hidden }
        }
        #endif
    }

    private var brand: some View {
        HStack {
            Wordmark(height: 25).accessibilityAddTraits(.isHeader)
            Spacer()
            NavigationLink(value: Pane.downloads) {
                Image(systemName: "arrow.down.circle").font(.title3).foregroundStyle(Color.gold).frame(width: 44, height: 44).glass(in: Circle()).contentShape(Circle())
            }
            .buttonStyle(.plain)
            .accessibilityLabel("Downloads")
        }
        .padding(.horizontal, 16)
    }

    private func read() async {
        do {
            let h: HomeContent = try await Engine.call("home_view")
            guard !Task.isCancelled else { return }
            let query: [String: Any] = ["query": ["limit": 20]]
            var films: [Title] = [], shows: [Title] = []
            if h.recentMovies.isEmpty, let p: Page<Movie> = try? await Engine.call("library_movies", query) { films = p.items.map(\.asTitle) }
            if h.recentSeries.isEmpty, let p: Page<Series> = try? await Engine.call("library_series", query) { shows = p.items.map(\.asTitle) }
            totals = try? await Engine.call("library_totals")
            hasKey = (try? await Engine.call("metadata_tmdb_configured")) ?? true
            movies = films
            series = shows
            home = h
            failure = nil
            await readRest(h)
        } catch {
            if home == nil { failure = error.localizedDescription }
        }
    }

    /// What is further down: the page does not wait for it.
    private func readRest(_ h: HomeContent) async {
        recent = (try? await Engine.call("library_recent_channels", ["limit": 6])) ?? []
        let marked: [String: Any] = ["query": ["favoritesOnly": true, "limit": 16]]
        let channels: Page<Channel>? = try? await Engine.call("library_channels", ["query": ["favoritesOnly": true, "limit": 6]])
        favorites = channels?.items ?? []
        let ids = Set((recent + favorites).map(\.id))
        if !ids.isEmpty, let found: [NowNext] = try? await Engine.call("guide_now_next", ["channelIds": Array(ids)]) {
            guide = Dictionary(found.map { ($0.channelId, $0) }, uniquingKeysWith: { $1 })
        }
        let films: Page<Movie>? = try? await Engine.call("library_movies", marked)
        let shows: Page<Series>? = try? await Engine.call("library_series", marked)
        saved = (films?.items.map(\.asTitle) ?? []) + (shows?.items.map(\.asTitle) ?? [])
        collections = (try? await Engine.call("discover_home")) ?? []
        // Looked up before the rest of the library.
        let shown = (h.featured + (h.top?.items ?? []) + h.continueMovies + h.continueSeries + h.recentMovies + h.recentSeries).map(\.asTitle) + movies + series + saved
        try? await Engine.run("metadata_prioritize", ["targets": shown.prefix(200).map { ["kind": $0.kind.rawValue, "id": $0.id] as [String: Any] }])
    }

    /* -------------------------------------------------------------- rows */

    @ViewBuilder private func rows(_ h: HomeContent, wide: Bool) -> some View {
        let live = recent.isEmpty ? favorites : recent
        let others = recent.isEmpty ? [] : favorites.filter { f in !recent.contains { $0.id == f.id } }
        shortcuts(wide: wide)
        if !live.isEmpty {
            section(recent.isEmpty ? "Live TV · your favourites" : "Live TV · recently watched", "What is on now", all: .live) { channelGrid(live, wide: wide) }
        }
        resumeRow("Continue watching movies", "Pick up where you stopped", h.continueMovies, wide: wide)
        resumeRow("Continue watching series", "The episode you are on", h.continueSeries, wide: wide)
        if let top = h.top, !top.items.isEmpty { ranked(top) } else if !ratingsHidden, let s = prefs.now { ratings(on: s.onlineMetadata) }
        if !others.isEmpty { section("Favourite channels", "Your saved live channels", all: .live) { channelGrid(others, wide: wide) } }
        becauseRow(h)
        posterRow("New movies", count(totals?.movies, "movie", "movies"), h.recentMovies.map(\.asTitle), all: .movies)
        posterRow("New series", count(totals?.series, "series", "series"), h.recentSeries.map(\.asTitle), all: .series)
        posterRow("Movies", count(totals?.movies, "movie", "movies"), movies, all: .movies)
        posterRow("Series", count(totals?.series, "series", "series"), series, all: .series)
        posterRow("Favourites", "Movies and series you saved", saved)
        sets
        if h.continueMovies.isEmpty, h.continueSeries.isEmpty, recent.isEmpty {
            Text("What you watch shows up here: channels you play, and movies and episodes you can resume.")
                .font(.subheadline).foregroundStyle(.secondary).padding(.horizontal, 16)
        }
    }

    private func count(_ n: Int?, _ one: String, _ many: String) -> String? { n.map { "\($0.formatted()) \($0 == 1 ? one : many) in your library" } }

    private func section<C: View>(_ name: String, _ note: String?, all tab: Tab? = nil, @ViewBuilder content: () -> C) -> some View {
        VStack(alignment: .leading, spacing: 12) {
            HStack(alignment: .firstTextBaseline) {
                VStack(alignment: .leading, spacing: 2) {
                    Text(name).font(.title3.bold()).accessibilityAddTraits(.isHeader)
                    if let note { Text(note).font(.footnote).foregroundStyle(.secondary) }
                }
                Spacer(minLength: 12)
                if let tab {
                    Button { player.tab = tab } label: {
                        HStack(spacing: 3) {
                            Text("See all")
                            Image(systemName: "chevron.right").imageScale(.small)
                        }
                        .font(.subheadline.weight(.medium)).foregroundStyle(Color.gold).frame(minHeight: 32).contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityLabel("See all, \(name)")
                }
            }
            .padding(.horizontal, 16)
            content()
        }
    }

    private func rail<C: View>(@ViewBuilder content: () -> C) -> some View {
        ScrollView(.horizontal, showsIndicators: false) {
            LazyHStack(alignment: .top, spacing: 14) { content() }.padding(.horizontal, 16)
        }
    }

    @ViewBuilder private func shortcuts(wide: Bool) -> some View {
        let areas: [(Tab, String, String, Int?, String)] = [
            (.live, "tv", "Live TV", totals?.channels, "channels"),
            (.movies, "film", "Movies", totals?.movies, "movies"),
            (.series, "rectangle.stack", "Series", totals?.series, "series"),
        ]
        HStack(spacing: 10) {
            ForEach(areas, id: \.0) { tab, icon, name, n, what in
                Button { player.tab = tab } label: {
                    HStack(spacing: 12) {
                        if wide { IconTile(icon: icon) }
                        VStack(alignment: .leading, spacing: 2) {
                            Text(name).font(.subheadline.weight(.semibold))
                            if let n { Text("\(n.formatted()) \(what)").font(.caption).foregroundStyle(.secondary).minimumScaleFactor(0.8) }
                        }
                        .lineLimit(1)
                        Spacer(minLength: 0)
                    }
                    .padding(.horizontal, 14).frame(minHeight: 62)
                    .glass(in: RoundedRectangle(cornerRadius: 20, style: .continuous))
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
            }
        }
        .padding(.horizontal, 16)
    }

    private func channelGrid(_ channels: [Channel], wide: Bool) -> some View {
        LazyVGrid(columns: [GridItem(.adaptive(minimum: 260), spacing: 12)], spacing: 12) {
            ForEach(channels.prefix(wide ? 6 : 4)) { c in
                let now = guide[c.id]?.now
                Button { player.play(.channel(c), among: channels) } label: {
                    HStack(spacing: 12) {
                        RoundedRectangle(cornerRadius: 9, style: .continuous).fill(Color.primary.opacity(0.07)).frame(width: 52, height: 38)
                            .overlay { Artwork(url: c.logo, width: 52, fit: true, mark: true).padding(4) }
                        VStack(alignment: .leading, spacing: 3) {
                            Text(c.name).font(.subheadline.weight(.semibold))
                            Text(now?.title ?? "No guide data").font(.caption).foregroundStyle(.secondary)
                            if let now { ProgressView(value: now.passed) }
                        }
                        .lineLimit(1)
                        Spacer(minLength: 0)
                    }
                    .padding(12).frame(minHeight: 66)
                    .background(Color.primary.opacity(0.06), in: RoundedRectangle(cornerRadius: 18, style: .continuous))
                    .overlay { if player.now?.isChannel(c.id) == true { RoundedRectangle(cornerRadius: 18, style: .continuous).stroke(Color.gold.opacity(0.6)) } }
                    .contentShape(Rectangle())
                }
                .buttonStyle(.plain)
            }
        }
        .padding(.horizontal, 16)
    }

    @ViewBuilder private func resumeRow(_ name: String, _ note: String, _ items: [DiscoverItem], wide: Bool) -> some View {
        if !items.isEmpty {
            section(name, note) {
                rail {
                    ForEach(items, id: \.key) { item in
                        Button { if item.play == nil { path.append(item.asTitle) } else { player.resume(item) } } label: { ResumeCard(item: item).frame(width: wide ? 280 : 244) }
                            .buttonStyle(.plain)
                            .contextMenu { Button("More info", systemImage: "info.circle") { path.append(item.asTitle) } }
                    }
                }
            }
        }
    }

    @ViewBuilder private func posterRow(_ name: String, _ note: String?, _ items: [Title], all tab: Tab? = nil) -> some View {
        if !items.isEmpty { section(name, note, all: tab) { posters(items) } }
    }

    private func posters(_ items: [Title]) -> some View {
        rail {
            ForEach(items, id: \.key) { item in
                NavigationLink(value: item) { Poster(title: item).frame(width: 124) }.buttonStyle(.plain)
            }
        }
    }

    private func ranked(_ set: TitleSet) -> some View {
        section(set.title, set.subtitle) {
            rail {
                ForEach(Array(set.items.prefix(10).enumerated()), id: \.element.key) { i, item in
                    NavigationLink(value: item.asTitle) {
                        HStack(alignment: .bottom, spacing: -16) {
                            Numeral(number: i + 1).fixedSize().padding(.bottom, -24)
                            PosterArt(url: item.poster, name: item.title)
                                .overlay(alignment: .bottomTrailing) {
                                    if let r = item.rating {
                                        Label(r.text, systemImage: "star.fill").labelStyle(Tight()).font(.caption2.weight(.semibold)).foregroundStyle(.white)
                                            .padding(.horizontal, 7).padding(.vertical, 4).background(.black.opacity(0.65), in: Capsule()).padding(6)
                                    }
                                }
                                .frame(width: 132)
                        }
                        .contentShape(Rectangle())
                    }
                    .buttonStyle(.plain)
                    .accessibilityElement(children: .ignore)
                    .accessibilityLabel("\(i + 1). \(item.title)")
                }
            }
            if let credit = set.attribution { Text(credit).font(.caption2).foregroundStyle(.secondary).padding(.horizontal, 16) }
        }
    }

    /// In the place of the Top 10 while no titles are rated: why, and what to do.
    private func ratings(on: Bool) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(alignment: .top) {
                Label("Top 10 and ratings", systemImage: "star.fill").font(.headline).labelStyle(Tight()).accessibilityAddTraits(.isHeader)
                Spacer()
                Button { ratingsHidden = true } label: {
                    Image(systemName: "xmark").font(.footnote.weight(.semibold)).foregroundStyle(.secondary).frame(width: 44, height: 44).contentShape(Rectangle())
                }
                .buttonStyle(.plain).padding(.top, -12).padding(.trailing, -12)
                .accessibilityLabel("Hide")
            }
            Text(!on ? "Your Top 10 is made from ratings found online. TUNR sends movie and series titles and years to TVmaze and Wikidata, and to TMDB if you add a key. Never your login, playlist or viewing history."
                : hasKey ? "TUNR is looking your titles up. The Top 10 shows once five of them have a rating."
                : "TUNR is looking your series up. Movies are rated by TMDB, which needs a free key. The Top 10 shows once five titles have a rating.")
                .font(.subheadline).foregroundStyle(.secondary).fixedSize(horizontal: false, vertical: true)
            HStack(spacing: 10) {
                if !on { Button("Turn on") { Task { await prefs.set(["onlineMetadata": true]) } }.mainButton() }
                if !hasKey {
                    Button("Add TMDB key") {
                        player.settingsPath = [.metadata]
                        player.tab = .settings
                    }
                    .sideButton()
                }
            }
        }
        .padding(18)
        .frame(maxWidth: 640, alignment: .leading)
        .glass(in: RoundedRectangle(cornerRadius: 24, style: .continuous))
        .padding(.horizontal, 16)
    }

    /// Every "Because you watched" row as one, with the title it is based on to choose.
    @ViewBuilder private func becauseRow(_ h: HomeContent) -> some View {
        let found = collections.filter { $0.id.hasPrefix("because-") }
        let all = found.isEmpty ? [h.recommended].compactMap { $0 } : found
        if let set = all.first(where: { $0.id == because }) ?? all.first, !set.items.isEmpty {
            VStack(alignment: .leading, spacing: 12) {
                VStack(alignment: .leading, spacing: 2) {
                    Text("Because you watched").font(.title3.bold()).accessibilityAddTraits(.isHeader)
                    if all.count > 1 {
                        Menu {
                            Picker("Based on", selection: Binding(get: { set.id }, set: { because = $0 })) { ForEach(all) { Text($0.seed).tag($0.id) } }
                        } label: {
                            HStack(spacing: 4) {
                                Text(set.seed).lineLimit(1)
                                Image(systemName: "chevron.down").imageScale(.small)
                            }
                            .font(.headline).foregroundStyle(Color.gold).frame(minHeight: 36).contentShape(Rectangle())
                        }
                        .menuStyle(.button).buttonStyle(.plain)
                    } else {
                        Text(set.seed).font(.headline).foregroundStyle(Color.gold)
                    }
                }
                .padding(.horizontal, 16)
                posters(set.items.map(\.asTitle)).id(set.id)
            }
        }
    }

    @ViewBuilder private var sets: some View {
        let all = collections.filter { $0.layout == "set" && !$0.items.isEmpty }
        if !all.isEmpty {
            section("Collections", "Your library, grouped by genre") {
                LazyVGrid(columns: [GridItem(.adaptive(minimum: 300), spacing: 14)], spacing: 14) {
                    ForEach(all) { set in NavigationLink(value: set) { SetCard(set: set) }.buttonStyle(.plain) }
                }
                .padding(.horizontal, 16)
            }
        }
    }
}

/* ----------------------------------------------------------------- cards */

/// Something to go on with: a wide picture with how far it is.
private struct ResumeCard: View {
    let item: DiscoverItem

    var body: some View {
        VStack(alignment: .leading, spacing: 7) {
            Banner(backdrop: item.backdrop, poster: item.poster, width: 280)
                .aspectRatio(16 / 9, contentMode: .fit)
                .overlay { LinearGradient(colors: [.clear, .black.opacity(0.85)], startPoint: UnitPoint(x: 0.5, y: 0.4), endPoint: .bottom) }
                .overlay(alignment: .bottom) {
                    VStack(alignment: .leading, spacing: 8) {
                        Text(item.title).font(.subheadline.bold()).foregroundStyle(.white).lineLimit(1)
                        ProgressView(value: min(max(item.progress ?? 0, 0), 1)).tint(.lamp)
                    }
                    .padding(12)
                }
                .clipShape(RoundedRectangle(cornerRadius: 16, style: .continuous))
            Text(item.subtitle ?? item.year.map(String.init) ?? " ").font(.caption).foregroundStyle(.secondary).lineLimit(1)
        }
        .contentShape(Rectangle())
        .accessibilityElement(children: .combine)
    }
}

/// A large outlined number, which SwiftUI's text cannot draw.
private struct Numeral: UIViewRepresentable {
    let number: Int

    /// The font's digits are made of parts that overlap: their outlines show
    /// inside the digit unless it is filled over them.
    final class Outlined: UILabel {
        override func drawText(in rect: CGRect) {
            guard let text = attributedText else { return }
            text.draw(in: rect)
            let filled = NSMutableAttributedString(attributedString: text)
            filled.removeAttribute(.strokeWidth, range: NSRange(location: 0, length: filled.length))
            filled.draw(in: rect)
        }
    }

    func makeUIView(context: Context) -> Outlined {
        let label = Outlined()
        label.isAccessibilityElement = false
        return label
    }

    func updateUIView(_ label: Outlined, context: Context) {
        label.attributedText = NSAttributedString(string: String(number), attributes: [
            .font: UIFont.systemFont(ofSize: 124, weight: .black),
            .kern: -8,
            .foregroundColor: UIColor(Color.ground),
            .strokeWidth: 3.2,
            .strokeColor: UIColor(Color.ink.opacity(0.45)),
        ])
    }
}

private struct SetCard: View {
    let set: TitleSet

    var body: some View {
        HStack(spacing: 0) {
            VStack(alignment: .leading, spacing: 4) {
                Text("COLLECTION").font(.caption2.weight(.semibold)).tracking(1.6).foregroundStyle(Color.gold)
                Text(set.title).font(.headline)
                Text(set.subtitle).font(.caption).foregroundStyle(.secondary)
            }
            .lineLimit(1)
            Spacer(minLength: 12)
            ZStack(alignment: .trailing) {
                ForEach(Array(set.items.filter { $0.poster != nil }.prefix(3).enumerated().reversed()), id: \.element.key) { i, item in
                    PosterArt(url: item.poster, name: "", width: 70, corner: 9).frame(width: 66)
                        .rotationEffect(.degrees(Double(i - 1) * -6))
                        .offset(x: CGFloat(i) * -28)
                }
            }
            .frame(width: 130, alignment: .trailing)
            .accessibilityHidden(true)
        }
        .padding(.leading, 20).padding(.trailing, 22).frame(height: 132)
        .background { LinearGradient(colors: [Color.gold.opacity(0.12), Color.primary.opacity(0.05)], startPoint: .topTrailing, endPoint: .bottomLeading) }
        .clipShape(RoundedRectangle(cornerRadius: 22, style: .continuous))
        .contentShape(Rectangle())
    }
}

/// The titles of a set: those it came with, then the rest of its genre as it is scrolled.
private struct SetPage: View {
    private struct More: Decodable {
        let items: [DiscoverItem]
        let more: Bool
    }

    let set: TitleSet
    @Environment(\.horizontalSizeClass) private var width
    @State private var items: [Title] = []
    @State private var offset = 0
    @State private var ended = false
    @State private var loading = false

    var body: some View {
        ScrollView {
            LazyVGrid(columns: [width == .regular ? GridItem(.adaptive(minimum: 148, maximum: 148), spacing: 16) : GridItem(.adaptive(minimum: 106, maximum: 180), spacing: 14)],
                      alignment: .leading, spacing: 18) {
                ForEach(items, id: \.key) { title in
                    NavigationLink(value: title) { Poster(title: title) }.buttonStyle(.plain)
                        .task { if title.key == items.last?.key { await more() } }
                }
            }
            .padding(16)
        }
        .background(Color.ground)
        .navigationTitle(set.title)
        .navigationBarTitleDisplayMode(.inline)
        .toolbar(.visible, for: .navigationBar)
        .onAppear {
            guard items.isEmpty else { return }
            items = set.items.map(\.asTitle)
            offset = set.items.count
            ended = !set.id.hasPrefix("genre-")
        }
    }

    private func more() async {
        guard !ended, !loading else { return }
        loading = true
        defer { loading = false }
        guard let page: More = try? await Engine.call("discover_genre", ["id": set.id, "offset": offset, "limit": 60]) else { return }
        offset += 60
        ended = !page.more
        let known = Set(items.map(\.key))
        items += page.items.map(\.asTitle).filter { !known.contains($0.key) }
    }
}
