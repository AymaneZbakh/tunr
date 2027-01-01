import SwiftUI

@main
struct TunrApp: App {
    @UIApplicationDelegateAdaptor private var delegate: AppDelegate
    @StateObject private var player = Player.shared
    @StateObject private var library = Library.shared
    @StateObject private var look = Look.shared

    var body: some Scene {
        WindowGroup {
            Group {
                if let failure = delegate.failure {
                    EmptyNote(icon: "exclamationmark.triangle", title: "TUNR could not start", text: failure)
                } else {
                    RootView()
                }
            }
            .overlay { if look.opening { Intro { look.opening = false } } }
            .environmentObject(player)
            .environmentObject(library)
            .environmentObject(look)
            .preferredColorScheme(Theme.named(look.theme).light ? .light : .dark)
            .tint(look.plain ? nil : Theme.named(look.theme).accent)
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
    @EnvironmentObject private var look: Look
    @Environment(\.scenePhase) private var phase

    var body: some View {
        ZStack {
            if !library.loaded {
                Color.ground.ignoresSafeArea()
            } else if library.welcoming {
                WelcomePage()
            } else {
                WithSideMenu {
                    TabView(selection: $player.tab) {
                        HomeView().tabItem { Label("Home", systemImage: "house") }.tag(Tab.home)
                        LiveView().tabItem { Label("Live TV", systemImage: "tv") }.tag(Tab.live)
                        GridPage(kind: .movie).tabItem { Label("Movies", systemImage: "film") }.tag(Tab.movies)
                        GridPage(kind: .series).tabItem { Label("Series", systemImage: "rectangle.stack") }.tag(Tab.series)
                        SettingsView().tabItem { Label("Settings", systemImage: "gearshape") }.tag(Tab.settings)
                    }
                }
            }
        }
        // Another theme draws every page again.
        .id(look.theme)
        // Outside what a new theme draws again: opened from a page that is gone,
        // it would lose the app's colours and show Apple's blue.
        .sheet(isPresented: $player.welcomeSettings) {
            SettingsView().id(look.theme).tint(Theme.named(look.theme).accent)
        }
        .overlay {
            ZStack {
                if player.expanded { FullPlayer().transition(.move(edge: .bottom)) }
            }
            .animation(look.motion, value: player.expanded)
        }
        .ignoresSafeArea(.keyboard)
        .onAppear { look.tintWindows() }
        .task { await Prefs.shared.load() }
        .task { await library.load() }
        .task { await Downloads.shared.start() }
        .onChange(of: phase) { phase in
            // iOS stops drawing for an app that is not in front.
            if phase == .background {
                player.pause()
                Downloads.shared.leave()
            } else if phase == .active {
                Task { await Downloads.shared.back() }
            }
        }
    }
}
