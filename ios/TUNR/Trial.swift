#if DEBUG
import SwiftUI

/// The trial on a simulated iPhone (scripts/ios/simulator.sh): uses the app by
/// itself and says how it went in the log. Not in the app people install.
@MainActor enum Trial {
    /// Opens a page of the player's menu, as a tap would.
    static let openMenu = Notification.Name("trial.menu")
    /// Shows Home with made-up titles, or opens one of its sets.
    static let madeHome = Notification.Name("trial.home")
    /// Puts a link in the address field, as pasting does.
    static let paste = Notification.Name("trial.paste")
    /// Opens a film's or series' page.
    static let openTitle = Notification.Name("trial.title")
    /// Opens what is on now on a channel of the guide, or closes it.
    static let openProgram = Notification.Name("trial.program")

    static func runIfAsked() {
        guard let list = ProcessInfo.processInfo.environment["TUNR_TRIAL_LIST"] else { return }
        Task {
            do { try await run(list) } catch { await say("failed: \(error.localizedDescription)") }
        }
    }

    private static func say(_ text: String) async { try? await Engine.run("app_rendered", ["view": "test: \(text)"]) }
    private static func wait(_ seconds: Double) async { try? await Task.sleep(nanoseconds: UInt64(seconds * 1e9)) }

    private static func until(_ what: String, _ seconds: Double, _ check: () async -> Bool) async throws {
        let end = Date().addingTimeInterval(seconds)
        while Date() < end {
            if await check() { return }
            await wait(0.2)
        }
        throw EngineFailure(kind: "trial", message: "waited too long for \(what)")
    }

    private static var shots = 0
    private static var clips = 0

    /// The script puts a file here once its picture is taken: on a slow computer
    /// that takes longer than any fixed wait.
    private static func answered(_ name: String) async {
        let file = FileManager.default.temporaryDirectory.appendingPathComponent("trial-\(name)").path
        for _ in 0 ..< 200 where !FileManager.default.fileExists(atPath: file) { await wait(0.2) }
    }

    /// Shows a page until it has been photographed.
    private static func show(_ name: String) async {
        await wait(1.5)
        shots += 1
        await say("shot \(name)")
        await answered("shot-\(shots)")
    }

    /// Films what happens.
    private static func film(_ name: String, _ act: () async -> Void) async {
        clips += 1
        await say("clip \(name)")
        await answered("filming-\(clips)")
        await act()
        await say("cut \(name)")
        await answered("filmed-\(clips)")
    }

    /// Opens and closes a page's categories while it is filmed.
    private static func filmCategories() async {
        await film("menumovie") {
            for _ in 0 ..< 4 {
                SideMenu.shared.open.toggle()
                await wait(1)
            }
        }
    }

    private static func slider(in view: UIView) -> UISlider? {
        view as? UISlider ?? view.subviews.lazy.compactMap { slider(in: $0) }.first
    }

    /// Moves the player's own slider as a finger does, twice in a row: what the
    /// second one asks for must be done as well.
    private static func slide() async throws {
        // Shows the controls, which have hidden themselves by now.
        NotificationCenter.default.post(name: openMenu, object: nil)
        var found: UISlider?
        try await until("the slider", 5) {
            let windows = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.flatMap(\.windows)
            found = windows.lazy.compactMap { slider(in: $0) }.first
            return found != nil
        }
        guard let bar = found else { return }
        func drag(to share: Float, holding: Double) async {
            bar.sendActions(for: .touchDown)
            for step in 1 ... 5 {
                bar.value = bar.maximumValue * share * Float(step) / 5
                bar.sendActions(for: .valueChanged)
                await wait(0.03)
            }
            await wait(holding)
            bar.sendActions(for: .touchUpInside)
        }
        func reached(_ share: Double) -> Bool {
            let s = Player.shared.state
            return abs((s?.position ?? 0) - (s?.duration ?? 0) * share) < 12
        }
        await drag(to: 0.5, holding: 0)
        try await until("the first move of the slider", 10) { reached(0.5) }
        await say("slider: one move works")
        await drag(to: 0.3, holding: 0)
        await wait(0.2)
        await drag(to: 0.8, holding: 0.8)
        try await until("the second of two quick moves of the slider", 10) { reached(0.8) }
        await say("slider: two quick moves work")
    }

    /// Home as a source with pictures, ratings and plots fills it. All made up.
    private static func madeUpHome() throws -> HomeContent {
        let at = "http://127.0.0.1:8123/"
        func item(_ n: Int, _ title: String, wide: Bool, play: Bool = false, series: Bool = false) -> [String: Any] {
            ["kind": series ? "series" : "movie", "id": 9000 + n, "title": title, "year": 2000 + n, "poster": at + "poster\(n % 12).jpg",
             // Some sources give the poster as the backdrop.
             "backdrop": at + (wide ? "wide.jpg" : "poster\(n % 12).jpg"),
             "rating": ["value": 9.1 - Double(n) / 10, "scale": 10, "source": "Example", "url": NSNull()], "progress": play ? 0.4 as Any : NSNull(),
             "subtitle": play && series ? "S1 E2 · The Long Way Home" as Any : NSNull(), "favorite": n == 2,
             "play": play ? ["kind": series ? "episode" : "movie", "id": 9000 + n] as [String: Any] : NSNull(),
             "overview": "A lighthouse keeper finds a boat with nobody in it, and a map of a coast that is on no other map. Three winters later somebody comes to ask for it back.",
             "genres": ["Drama", "Mystery"], "runtimeMin": 112, "cast": ["Ann Example", "Bo Sample"], "source": "Test playlist"]
        }
        let ten = (1 ... 10).map { item($0, ["Quiet Harbour", "The Paper Bridge", "Winter Signal"][$0 % 3] + " \($0)", wide: $0 % 2 == 0) }
        func set(_ id: String, _ title: String, _ layout: String) -> [String: Any] {
            ["id": id, "title": title, "subtitle": "From your library", "layout": layout, "items": ten, "attribution": "Ratings from an example"]
        }
        let all: [String: Any] = [
            "featured": [item(1, "The Keeper of the Northern Lighthouse", wide: true, play: true, series: true), item(2, "Paper Bridge", wide: false), item(3, "Winter Signal", wide: true)],
            "continueMovies": [item(4, "Golden Orchard", wide: true, play: true), item(5, "Silver Mirror", wide: false, play: true)],
            "continueSeries": [item(6, "River Station", wide: true, play: true, series: true)],
            "recommended": set("because-1", "Because you watched Quiet Harbour", "poster"), "top": set("top", "Top 10 in your library", "ranked"),
            "recentMovies": ten, "recentSeries": ten,
        ]
        return try JSONDecoder().decode(HomeContent.self, from: JSONSerialization.data(withJSONObject: all))
    }

    /// The page on the screen, moved down.
    private static func scroll(to y: CGFloat) {
        func page(in view: UIView) -> UIScrollView? {
            if let s = view as? UIScrollView, s.window != nil, s.bounds.width > 300, s.contentSize.height + s.adjustedContentInset.top + s.adjustedContentInset.bottom > s.bounds.height + 50 { return s }
            return view.subviews.lazy.compactMap { page(in: $0) }.first
        }
        let windows = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.flatMap(\.windows)
        guard let s = windows.lazy.compactMap({ page(in: $0) }).first else { return }
        s.setContentOffset(CGPoint(x: s.contentOffset.x, y: y - s.adjustedContentInset.top), animated: false)
    }

    /// Turns the device. Its pictures stay upright, with the page sideways.
    private static func turn(_ way: UIInterfaceOrientationMask) async {
        let scene = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.first
        scene?.requestGeometryUpdate(.iOS(interfaceOrientations: way)) { error in Task { await say("not turned: \(error.localizedDescription)") } }
        await wait(2)
        let size = scene?.windows.first?.bounds.size ?? .zero
        await say("turned to \(Int(size.width))x\(Int(size.height))")
    }

    /// An iPad is not turned by an app: Home as wide as on one held sideways, made to fit.
    private static func wide(_ made: HomeContent) async {
        guard let scene = UIApplication.shared.connectedScenes.compactMap({ $0 as? UIWindowScene }).first else { return }
        let size = CGSize(width: 1180, height: 820)
        let page = UIHostingController(rootView: HomeView().environmentObject(Player.shared).environmentObject(Library.shared).environmentObject(Look.shared)
            .environment(\.horizontalSizeClass, .regular).tint(Theme.named(Look.shared.theme).accent))
        let holder = UIViewController()
        holder.view.backgroundColor = .black
        holder.addChild(page)
        holder.view.addSubview(page.view)
        let window = UIWindow(windowScene: scene)
        window.overrideUserInterfaceStyle = .dark
        window.rootViewController = holder
        window.windowLevel = .alert
        window.isHidden = false
        let scale = window.bounds.width / size.width
        page.view.bounds = CGRect(origin: .zero, size: size)
        page.view.center = CGPoint(x: window.bounds.midX, y: 200 + size.height * scale / 2)
        page.view.transform = CGAffineTransform(scaleX: scale, y: scale)
        page.didMove(toParent: holder)
        await wait(4)
        NotificationCenter.default.post(name: madeHome, object: made)
        await wait(2)
        await show("homeside")
        await wait(8)
        await show("homesidenext")
        window.isHidden = true
        window.rootViewController = nil
    }

    private static func homes() async throws {
        let player = Player.shared
        player.tab = .home
        await wait(2)
        await show("homewatched")
        scroll(to: 330)
        await show("homeratings")
        scroll(to: 700)
        await show("homesets")
        scroll(to: 0)
        let made = try madeUpHome()
        NotificationCenter.default.post(name: madeHome, object: made)
        await wait(2)
        await show("homefull")
        await wait(8)
        await show("homenext")
        for (name, y) in [("homerows", 560.0), ("homemore", 1250)] {
            scroll(to: y)
            await show(name)
        }
        scroll(to: 0)
        if UIDevice.current.userInterfaceIdiom == .pad {
            await wide(made)
        } else {
            await turn(.landscapeRight)
            await show("homeside")
            await wait(9)
            await show("homesidenext")
            await turn(.portrait)
        }
        NotificationCenter.default.post(name: madeHome, object: made.top)
        await show("homeset")
        NotificationCenter.default.post(name: madeHome, object: nil)
    }

    /// What is opened while a search is being typed: its keyboard goes away.
    private static func search(then open: () -> Void) async throws {
        let windows = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.flatMap(\.windows)
        // Pages once shown stay: the one on the screen has a window and a place.
        let fields = windows.flatMap { allFields($0) }.filter { $0.window != nil && !$0.isHidden && $0.bounds.width > 0 }
        await say("search fields \(fields.count)")
        guard let field = fields.first(where: { $0.becomeFirstResponder() }) else { throw EngineFailure(kind: "trial", message: "no search field") }
        await wait(1)
        try check("the search has the keyboard", field.isFirstResponder)
        open()
        try await until("the keyboard to close", 4) { !field.isFirstResponder }
    }

    private static func allFields(_ view: UIView) -> [UITextField] {
        (view as? UITextField).map { [$0] } ?? view.subviews.flatMap { allFields($0) }
    }

    /// The guide, what a programme is about, and a past one watched again.
    private static func guide(_ channels: [Channel]) async throws {
        let player = Player.shared
        player.tab = .live
        UserDefaults.standard.set(true, forKey: "liveGuide")
        try await until("the guide", 40) { Library.shared.guides.values.contains { $0.phase == "ready" } }
        let midnight = Calendar.current.startOfDay(for: Date()).timeIntervalSince1970 * 1000, now = Date().timeIntervalSince1970 * 1000
        let rows: [GuideRow] = try await Engine.call("guide_grid", ["channelIds": channels.map(\.id), "fromMs": midnight - 86_400_000, "toMs": midnight + 86_400_000])
        await say("guide rows \(rows.map(\.programs.count))")
        try check("a guide for five of the six channels", rows.filter { $0.programs.count > 20 }.count == 5)
        await show("guide")
        NotificationCenter.default.post(name: openProgram, object: channels[0])
        await show("program")
        NotificationCenter.default.post(name: openProgram, object: nil)
        await wait(1)
        if UIDevice.current.userInterfaceIdiom == .phone {
            await turn(.landscapeRight)
            await show("guideside")
            SideMenu.shared.open = true
            await show("menuside")
            SideMenu.shared.open = false
            await wait(1)
            scroll(to: 190)
            await show("guidedown")
            scroll(to: 0)
            await wait(1)
            await turn(.portrait)
        }
        guard let past = rows.first(where: { $0.channelId == channels[0].id })?.programs.last(where: { $0.catchup && $0.endMs < now }) else {
            throw EngineFailure(kind: "trial", message: "nothing to watch again")
        }
        player.play(.replay(past, on: channels[0]))
        try await until("the replay", 40) { player.state?.phase == "playing" && (player.state?.position ?? 0) > 2 }
        await show("replay")
        player.stop()
        player.play(.channel(channels[1]), among: channels)
        try await until("a channel from the guide", 30) { player.state?.phase == "playing" }
        player.show(full: false)
        await show("guideplaying")
        player.stop()
        UserDefaults.standard.set(false, forKey: "liveGuide")
        await show("livenow")
    }

    /// The guide's page with a source that has none.
    private static func noGuide(_ picked: URL) async throws {
        let library = Library.shared
        let old = library.sources
        try await library.add(kind: "m3u", name: "No guide", config: ["path": PlaylistFile.keep(picked)], secret: nil)
        for source in old { await library.remove(source) }
        Player.shared.tab = .live
        UserDefaults.standard.set(true, forKey: "liveGuide")
        try await until("the list without a guide", 20) { library.sources.first.flatMap { library.progress(of: $0) }?.phase == "ready" }
        await wait(3)
        await show("guidenone")
        UserDefaults.standard.set(false, forKey: "liveGuide")
    }

    private static func check(_ what: String, _ right: Bool) throws {
        if !right { throw EngineFailure(kind: "trial", message: "wrong: \(what)") }
    }

    /// Links that hold an Xtream login, and links that do not. All made up.
    private static func links() throws {
        let found = XtreamLink(" http://tv.example:8080/box/get.php?username=ann&password=a%26b+c&type=m3u_plus&output=ts ")
        try check("an Xtream link", found?.server == "http://tv.example:8080/box" && found?.username == "ann" && found?.password == "a&b c")
        try check("an Xtream server", XtreamLink("https://tv.example/get.php?username=ann&password=b")?.server == "https://tv.example")
        for plain in ["http://tv.example/list.m3u", "http://tv.example/get.php?username=ann", "http://tv.example/get.php?username=&password=b", "ftp://tv.example/get.php?username=a&password=b", "get.php", ""] {
            try check("a link that is none", XtreamLink(plain) == nil)
        }
    }

    /// Keeps a film on the device, plays it from there, and deletes it.
    private static func download(_ m: Title) async throws {
        let player = Player.shared
        let downloads = Downloads.shared
        let add: [String: Any?] = ["item": ["kind": "movie", "id": m.id], "variant": nil]
        var refused = ""
        do { try await downloads.run("download_add", add) } catch { refused = error.localizedDescription }
        try check("saving was not refused before it is allowed: \(refused)", refused.hasPrefix("Saving is off"))
        let sources: [SourceSaving] = try await Engine.call("media_sources")
        for s in sources { try await Engine.run("media_source_set", ["providerId": s.providerId, "allowSaving": true, "maxConnections": nil]) }
        try await downloads.run("download_add", add)
        player.tab = .settings
        player.settingsPath = [.downloads]
        try await until("the download to begin", 20) { (downloads.of("movie", m.id)?.bytesDone ?? 0) > 0 }
        try await downloads.run("download_pause", ["id": downloads.of("movie", m.id)?.id])
        try await until("the download to pause", 10) { downloads.of("movie", m.id).map { $0.state == "paused" || $0.ready } == true }
        await show("downloading")
        if let d = downloads.of("movie", m.id), !d.ready { try await downloads.run("download_resume", ["id": d.id]) }
        try await until("the download", 90) { downloads.of("movie", m.id)?.ready == true }
        await show("downloaded")
        guard let d = downloads.of("movie", m.id) else { return }
        player.play(d.playing)
        try await until("the downloaded film", 20) { player.state?.phase == "playing" && (player.state?.position ?? 0) > 1 }
        await say("downloaded \(Int(d.bytesDone)) bytes and played them")
        player.stop()
        await downloads.remove(d)
        try check("the download was not deleted", downloads.items.isEmpty)
        player.settingsPath = []
    }

    private static func run(_ list: String) async throws {
        let player = Player.shared
        let library = Library.shared
        let prefs = Prefs.shared
        await wait(3)
        await show("empty")
        try links()
        NotificationCenter.default.post(name: paste, object: "http://tv.example:8080/get.php?username=ann&password=example&type=m3u_plus")
        await show("xtream")
        await film("intro") {
            Look.shared.opening = true
            await wait(3)
        }
        player.welcomeSettings = true
        await wait(1)
        player.settingsPath = [.general]
        await wait(1)
        await prefs.set(["theme": "forest"])
        await show("firsttheme")
        player.settingsPath = []
        await show("firstback")
        player.welcomeSettings = false
        await prefs.set(["theme": "dark"])
        await wait(1)
        // Kept and read as a file chosen in the Files app is.
        let picked = FileManager.default.temporaryDirectory.appendingPathComponent("picked.m3u")
        try Data("#EXTM3U\n#EXTINF:-1 group-title=\"Kids\",From a file\n\(list.replacingOccurrences(of: "list.m3u", with: "one.ts"))\n".utf8).write(to: picked)
        try await library.add(kind: "m3u", name: "My file", config: ["path": PlaylistFile.keep(picked)], secret: nil)
        try await until("the file", 20) { library.sources.first.flatMap { library.progress(of: $0) }?.phase == "ready" }
        await say("file read, \(library.sources.first.flatMap { library.progress(of: $0) }?.summary.channels ?? 0) channels")
        await library.remove(library.sources[0])
        try await until("the first page", 5) { library.welcoming && library.sources.isEmpty }
        try await library.add(kind: "m3u", name: "Test playlist", secret: ["url": list])
        await show("import")
        var channels: [Channel] = []
        try await until("the channels", 60) {
            let page: Page<Channel>? = try? await Engine.call("library_channels", ["query": ["limit": 10]])
            channels = page?.items ?? []
            return !channels.isEmpty && !library.imports.values.contains(where: \.running) && !library.welcoming
        }
        await say("imported \(channels.count) channels")
        await show("home")
        player.tab = .live
        await show("live")
        func lists(in view: UIView) -> [UICollectionView] { (view as? UICollectionView).map { [$0] } ?? view.subviews.flatMap { lists(in: $0) } }
        let listed = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.flatMap(\.windows).flatMap { lists(in: $0) }
            .filter { $0.window != nil }.map { list in (0 ..< list.numberOfSections).map { list.numberOfItems(inSection: $0) }.reduce(0, +) }.max() ?? 0
        try check("Live TV lists its \(channels.count) channels: \(listed) rows", listed >= channels.count)
        SideMenu.shared.open = true
        await show("categories")
        SideMenu.shared.open = false
        try await guide(channels)
        try await search { player.play(.channel(channels[0]), among: channels) }
        guard player.expanded else { throw EngineFailure(kind: "trial", message: "the channel did not open full screen") }
        try await until("the picture", 30) { player.state?.phase == "playing" && (player.state?.position ?? 0) > 2 }
        let s = player.state
        await say("playing \(s?.videoWidth ?? 0)x\(s?.videoHeight ?? 0) decoder \(s?.hwdec ?? "software")")
        await show("full")
        let before = player.state?.position ?? 0
        player.show(full: false)
        await show("small")
        try await until("the small player to go on playing", 15) { player.state?.phase == "playing" && (player.state?.position ?? 0) > before + 3 }
        player.play(.channel(channels[0]), among: channels)
        await show("large")
        player.show(full: false)
        player.tab = .movies
        await show("movies")
        scroll(to: 500)
        await show("moviesdown")
        // Typed in at the bottom, what it finds comes in at the top: it stays there, with its keyboard.
        let low = UIApplication.shared.connectedScenes.compactMap { $0 as? UIWindowScene }.flatMap(\.windows).flatMap { allFields($0) }
            .filter { $0.window != nil && $0.bounds.width > 0 }.max { $0.convert($0.bounds, to: nil).minY < $1.convert($1.bounds, to: nil).minY }
        guard let low, let window = low.window, low.convert(low.bounds, to: nil).minY > window.bounds.height / 2 else {
            throw EngineFailure(kind: "trial", message: "no search at the bottom")
        }
        try check("the search at the bottom has the keyboard", low.becomeFirstResponder())
        await wait(1)
        low.insertText("paper")
        await show("searching")
        try check("the search at the bottom keeps the keyboard", low.isFirstResponder && low.text == "paper")
        low.selectAll(nil)
        low.deleteBackward()
        closeKeyboard()
        await show("moviestop")
        await filmCategories()
        player.stop()
        let movies: Page<Movie> = try await Engine.call("library_movies", ["query": ["limit": 5]])
        guard let m = movies.items.first else { throw EngineFailure(kind: "trial", message: "no films") }
        // Stopped and asked for again at once: the last thing asked for plays.
        for _ in 0 ..< 15 {
            player.play(.movie(m.asTitle))
            try? await Task.sleep(nanoseconds: 60_000_000)
            player.stop()
        }
        player.play(.movie(m.asTitle))
        try await until("the film", 30) { player.state?.phase == "playing" && (player.state?.position ?? 0) > 2 }
        player.seek(to: 60)
        try await until("the film further on", 20) { player.state?.phase == "playing" && (player.state?.position ?? 0) > 61 }
        await show("film")
        try await slide()
        for (name, page) in [("menu", PlayerMenu.Page.main), ("menulook", .look), ("menudetails", .details)] {
            NotificationCenter.default.post(name: openMenu, object: page)
            await show(name)
        }
        NotificationCenter.default.post(name: openMenu, object: nil)
        await wait(1)
        player.command(["type": "setSpeed", "speed": 1.5])
        try await until("the speed", 5) { player.state?.speed == 1.5 }
        player.resize("fill")
        await show("filled")
        player.resize("auto")
        player.show(full: false)
        await show("filmsmall")
        player.stop()
        player.tab = .series
        await show("series")
        let all: Page<Series> = try await Engine.call("library_series", ["query": ["limit": 5]])
        guard let s = all.items.first else { throw EngineFailure(kind: "trial", message: "no series") }
        let page: SeriesPage = try await Engine.call("library_series_page", ["id": s.seriesId])
        try check("the languages \(page.languages) of \(all.items.count) series", all.items.count == 1 && Set(page.languages) == ["en", "fr"])
        NotificationCenter.default.post(name: openTitle, object: s.asTitle)
        await show("languages")
        try await download(m.asTitle)
        try await homes()
        player.tab = .settings
        await show("settings")
        for (name, pane) in [("general", Pane.general), ("playback", .playback), ("guide", .guide), ("metadata", .metadata), ("privacy", .privacy),
                             ("storage", .storage), ("groups", .groups), ("about", .about)] {
            player.settingsPath = [pane]
            await show(name)
        }
        player.settingsPath = [.general]
        await prefs.set(["theme": "sand", "bufferProfile": "balanced"])
        guard prefs.now?.theme == "sand", prefs.now?.bufferProfile == "balanced" else { throw EngineFailure(kind: "trial", message: "settings were not saved") }
        await show("sand")
        guard player.settingsPath == [.general] else { throw EngineFailure(kind: "trial", message: "a new theme left the page") }
        player.settingsPath = []
        await show("sandback")
        Look.shared.plain = true
        await show("plain")
        player.tab = .live
        await show("plainlive")
        Look.shared.plain = false
        player.tab = .movies
        await show("sandmovies")
        let backup: Backup = try await Engine.call("backup_create")
        try await Engine.run("backup_restore", ["name": backup.name])
        try await Engine.run("parental_set_pin", ["current": nil, "pin": "2580"])
        try await Engine.run("parental_unlock", ["pin": "2580"])
        try await Engine.run("parental_remove_pin", ["current": "2580"])
        for command in ["storage_clear_cache", "storage_clear_images", "storage_compact", "search_rebuild", "progress_clear", "guide_sources_list"] {
            try await Engine.run(command)
        }
        try await noGuide(picked)
        await say("finished")
    }
}
#endif
