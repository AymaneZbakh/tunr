#if DEBUG
import SwiftUI

/// The trial on a simulated iPhone (scripts/ios/simulator.sh): uses the app by
/// itself and says how it went in the log. Not in the app people install.
@MainActor enum Trial {
    /// Opens the categories of Live TV, as a tap would.
    static let openCategories = Notification.Name("trial.categories")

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

    /// Shows a page for long enough to be photographed.
    private static func show(_ name: String) async {
        await wait(2)
        await say("shot \(name)")
        await wait(5)
    }

    private static func run(_ list: String) async throws {
        let player = Player.shared
        await wait(2)
        await show("empty")
        try await Library.shared.add(kind: "m3u", name: "Test", server: nil, username: nil, secret: ["url": list])
        var channels: [Channel] = []
        try await until("the channels", 40) {
            let page: Page<Channel>? = try? await Engine.call("library_channels", ["query": ["limit": 10]])
            channels = page?.items ?? []
            return !channels.isEmpty && !Library.shared.imports.values.contains(where: \.running)
        }
        await say("imported \(channels.count) channels")
        player.tab = .live
        await show("live")
        NotificationCenter.default.post(name: openCategories, object: nil)
        await show("categories")
        NotificationCenter.default.post(name: openCategories, object: nil)
        player.play(.channel(channels[0]), among: channels)
        try await until("the picture", 30) { player.state?.phase == "playing" && (player.state?.position ?? 0) > 2 }
        let s = player.state
        await say("playing \(s?.videoWidth ?? 0)x\(s?.videoHeight ?? 0) decoder \(s?.hwdec ?? "software")")
        await show("inline")
        player.show(full: true)
        await show("full")
        player.show(full: false)
        player.tab = .movies
        await show("movies")
        player.stop()
        player.tab = .home
        await show("home")
        let movies: Page<Movie> = try await Engine.call("library_movies", ["query": ["limit": 5]])
        if let m = movies.items.first {
            player.play(.movie(m.asTitle))
            try await until("the film", 30) { player.state?.phase == "playing" && (player.state?.position ?? 0) > 2 }
            await show("film")
            player.stop()
        }
        player.tab = .series
        await show("series")
        player.tab = .settings
        await show("settings")
        await say("finished")
    }
}
#endif
