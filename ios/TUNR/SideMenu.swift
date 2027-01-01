import SwiftUI

/// The categories of Live TV, Movies and Series, and which one each shows.
@MainActor final class SideMenu: ObservableObject {
    static let shared = SideMenu()
    @Published var open = false
    @Published fileprivate(set) var categories: [Tab: [Category]] = [:]
    @Published fileprivate var choices: [Tab: Choice] = [:]
    /// Tapped, and shown once the menu has gone.
    @Published fileprivate var picked: Choice?

    static func kind(_ tab: Tab) -> String? {
        switch tab {
        case .live: return "live"
        case .movies: return "movie"
        case .series: return "series"
        default: return nil
        }
    }

    func choice(_ tab: Tab) -> Choice { choices[tab] ?? .all }

    fileprivate func read(_ tab: Tab) async {
        guard let kind = Self.kind(tab), let found: [Category] = try? await Engine.call("library_categories", ["kind": kind]) else { return }
        categories[tab] = found
    }

    /// Where the menu covers the page, it leaves first, then the page changes:
    /// both at once would stutter.
    fileprivate func pick(_ value: Choice, for tab: Tab, closing: Bool) {
        guard closing else {
            choices[tab] = value
            return
        }
        picked = value
        open = false
        Task {
            try? await Task.sleep(nanoseconds: 300_000_000)
            guard picked == value else { return }
            choices[tab] = value
            picked = nil
        }
    }
}

/// The pages with the menu at their left. On an iPad they make room for it; on
/// an iPhone, which has none, it slides over them. It starts at the top of the
/// screen, so that its button stays as high open as closed.
struct WithSideMenu<Pages: View>: View {
    @ViewBuilder let pages: Pages
    @EnvironmentObject private var player: Player
    @EnvironmentObject private var look: Look
    @ObservedObject private var menu = SideMenu.shared
    @Environment(\.horizontalSizeClass) private var width

    private static var place: CGFloat { 292 }

    var body: some View {
        let beside = width == .regular && UIDevice.current.userInterfaceIdiom == .pad
        let has = SideMenu.kind(player.tab) != nil
        let shown = menu.open && has
        ZStack(alignment: .leading) {
            Color.ground.ignoresSafeArea()
            pages.padding(.leading, shown && beside ? Self.place : 0)
            if shown, !beside {
                Color.black.opacity(0.4).ignoresSafeArea().transition(.opacity)
                    .onTapGesture { menu.open = false }
                    .accessibilityLabel("Close categories").accessibilityAddTraits(.isButton)
            }
            // Always there, beyond the edge while closed: glass that is taken away
            // vanishes at once instead of sliding out with the page.
            if has {
                MenuPanel(tab: player.tab, beside: beside)
                    .frame(width: Self.place - 10)
                    .padding(.leading, 10)
                    // As high as the page's own buttons, and above the tabs.
                    .padding(.top, -6).padding(.bottom, beside ? 0 : 56)
                    // Far enough for an iPhone held sideways, whose page starts
                    // some way in, beside the camera.
                    .offset(x: shown ? 0 : -Self.place - 110)
                    .allowsHitTesting(shown)
                    .accessibilityHidden(!shown)
            }
        }
        .animation(look.motion, value: shown)
    }
}

private struct MenuPanel: View {
    let tab: Tab
    let beside: Bool
    @EnvironmentObject private var library: Library
    @ObservedObject private var menu = SideMenu.shared
    @State private var find = ""
    @FocusState private var finding: Bool

    var body: some View {
        let all = menu.categories[tab] ?? []
        let shown = find.isEmpty ? all : all.filter { $0.name.localizedCaseInsensitiveContains(find) }
        VStack(alignment: .leading, spacing: 8) {
            HStack {
                Wordmark(height: 21)
                Spacer()
                Button { menu.open = false } label: {
                    Image(systemName: "sidebar.left").font(.title3).foregroundStyle(Color.gold).frame(width: 44, height: 44).contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel("Close categories")
            }
            .padding(.leading, 20).padding(.trailing, 8).padding(.top, 6)
            Text("Categories").font(.footnote.weight(.semibold)).foregroundStyle(.secondary).padding(.leading, 20).padding(.top, 4)
            if all.count > 10 {
                TextField("Find a category", text: $find)
                    .autocorrectionDisabled()
                    .focused($finding)
                    .padding(.horizontal, 14).frame(height: 40)
                    .background(Color.primary.opacity(0.08), in: Capsule())
                    .padding(.horizontal, 12)
            }
            ScrollView {
                LazyVStack(spacing: 2) {
                    if find.isEmpty {
                        row(tab == .live ? "All channels" : tab == .movies ? "All movies" : "All series", nil, .all)
                        row("Favourites", nil, .favorites)
                    }
                    ForEach(shown) { row($0.name, $0.items, .category($0.name)) }
                }
                .padding(.horizontal, 10).padding(.bottom, 12)
            }
        }
        .frame(maxHeight: .infinity, alignment: .top)
        .clipShape(RoundedRectangle(cornerRadius: 28, style: .continuous))
        .glass(in: RoundedRectangle(cornerRadius: 28, style: .continuous))
        .task(id: "\(tab) \(library.revision)") { await menu.read(tab) }
        .onChange(of: tab) { _ in find = "" }
        .onChange(of: menu.open) { open in
            if !open {
                finding = false
                find = ""
            }
        }
    }

    private func row(_ name: String, _ count: Int?, _ value: Choice) -> some View {
        let on = (menu.picked ?? menu.choice(tab)) == value
        return Button { menu.pick(value, for: tab, closing: !beside) } label: {
            HStack {
                Text(name).fontWeight(on ? .semibold : .regular).foregroundStyle(on ? Color.gold : Color.primary).lineLimit(1)
                Spacer()
                if let count { Text(count.formatted()).font(.footnote).foregroundStyle(.secondary) }
            }
            .padding(.horizontal, 14).frame(minHeight: 46)
            .background(on ? Color.primary.opacity(0.1) : .clear, in: Capsule())
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
        .accessibilityAddTraits(on ? .isSelected : [])
    }
}

/// The button that opens the menu. The menu has its own to close it: there is
/// never more than one.
private struct MenuButton: ViewModifier {
    @ObservedObject private var menu = SideMenu.shared

    func body(content: Content) -> some View {
        content.toolbar {
            if !menu.open {
                ToolbarItem(placement: .topBarLeading) {
                    Button { menu.open = true } label: { Image(systemName: "sidebar.left").foregroundStyle(Color.gold) }.accessibilityLabel("Categories")
                }
            }
        }
    }
}

extension View {
    func menuButton() -> some View { modifier(MenuButton()) }
}
