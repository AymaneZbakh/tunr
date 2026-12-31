import SwiftUI

@main
struct TunrApp: App {
    @UIApplicationDelegateAdaptor private var delegate: AppDelegate
    @StateObject private var player = Player.shared
    @StateObject private var library = Library.shared

    var body: some Scene {
        WindowGroup {
            Group {
                if let failure = delegate.failure {
                    EmptyNote(icon: "exclamationmark.triangle", title: "TUNR could not start", text: failure)
                } else {
                    RootView()
                }
            }
            .environmentObject(player)
            .environmentObject(library)
            .preferredColorScheme(.dark)
            .tint(.gold)
        }
    }
}

final class AppDelegate: NSObject, UIApplicationDelegate {
    private(set) var failure: String?

    func application(_ application: UIApplication, didFinishLaunchingWithOptions options: [UIApplication.LaunchOptionsKey: Any]? = nil) -> Bool {
        failure = Engine.start()
        #if DEBUG
        if failure == nil { Trial.runIfAsked() }
        #endif
        return true
    }
}

enum Tab: Hashable { case home, live, movies, series, settings }

struct RootView: View {
    @EnvironmentObject private var player: Player
    @EnvironmentObject private var library: Library
    @Environment(\.scenePhase) private var phase

    var body: some View {
        GeometryReader { box in
            ZStack {
                TabView(selection: $player.tab) {
                    HomeView().tabItem { Label("Home", systemImage: "house") }.tag(Tab.home)
                    LiveView().tabItem { Label("Live TV", systemImage: "tv") }.tag(Tab.live)
                    GridPage(kind: .movie).tabItem { Label("Movies", systemImage: "film") }.tag(Tab.movies)
                    GridPage(kind: .series).tabItem { Label("Series", systemImage: "rectangle.stack") }.tag(Tab.series)
                    SettingsView().tabItem { Label("Settings", systemImage: "gearshape") }.tag(Tab.settings)
                }
                if player.expanded {
                    FullPlayer().transition(.move(edge: .bottom)).zIndex(1)
                }
            }
            .onChange(of: box.size.width > box.size.height) { wide in player.turned(wide: wide) }
        }
        .ignoresSafeArea(.keyboard)
        .task { await library.load() }
        .onChange(of: phase) { phase in
            // iOS stops drawing for an app that is not in front.
            if phase == .background { player.pause() }
        }
    }
}
