import ImageIO
import SwiftUI

/// The same themes as on Windows (src/themes.css).
struct Theme: Identifiable {
    let id: String
    let name: String
    let ground: Color
    let surface: Color
    let accent: Color
    var light = false

    static let all = [
        Theme(id: "dark", name: "Dark", ground: rgb(11, 12, 16), surface: rgb(28, 30, 36), accent: rgb(201, 165, 106)),
        Theme(id: "black", name: "Black", ground: rgb(0, 0, 0), surface: rgb(17, 17, 18), accent: rgb(201, 165, 106)),
        Theme(id: "light", name: "White", ground: rgb(243, 242, 239), surface: rgb(255, 255, 255), accent: rgb(134, 94, 26), light: true),
        Theme(id: "sand", name: "Sand", ground: rgb(240, 231, 214), surface: rgb(250, 244, 232), accent: rgb(150, 74, 32), light: true),
        Theme(id: "forest", name: "Forest", ground: rgb(9, 19, 14), surface: rgb(20, 35, 27), accent: rgb(134, 201, 138)),
        Theme(id: "ocean", name: "Ocean", ground: rgb(8, 16, 28), surface: rgb(18, 32, 50), accent: rgb(98, 182, 234)),
        Theme(id: "violet", name: "Violet", ground: rgb(16, 12, 26), surface: rgb(33, 26, 50), accent: rgb(184, 156, 245)),
        Theme(id: "ember", name: "Ember", ground: rgb(21, 11, 10), surface: rgb(41, 24, 22), accent: rgb(236, 122, 94)),
    ]
    static func named(_ id: String?) -> Theme { all.first { $0.id == id } ?? all[0] }
    fileprivate(set) static var current = named(UserDefaults.standard.string(forKey: "theme"))

    private static func rgb(_ r: Double, _ g: Double, _ b: Double) -> Color { Color(red: r / 255, green: g / 255, blue: b / 255) }
}

/// The theme and motion chosen in Settings, known before the library opens.
@MainActor final class Look: ObservableObject {
    static let shared = Look()
    @Published private(set) var theme = Theme.current.id
    /// The intro is on the screen: once each time TUNR starts.
    @Published var opening = true
    /// Without the app's own tint, for the trial: what the system then shows
    /// must still be the theme's colour, never Apple's blue.
    @Published var plain = false
    @Published private var moves = UserDefaults.standard.string(forKey: "motion") ?? "full"

    func use(theme: String, motion: String) {
        UserDefaults.standard.set(theme, forKey: "theme")
        UserDefaults.standard.set(motion, forKey: "motion")
        Theme.current = .named(theme)
        if self.theme != Theme.current.id {
            self.theme = Theme.current.id
            tintWindows()
        }
        if moves != motion { moves = motion }
    }

    /// What the system colours by itself takes the theme's colour too.
    func tintWindows() {
        for case let scene as UIWindowScene in UIApplication.shared.connectedScenes {
            for window in scene.windows { window.tintColor = UIColor(Theme.current.accent) }
        }
    }

    /// How things slide in and out; nil when they should not.
    var motion: Animation? {
        moves == "reduced" || (moves == "system" && UIAccessibility.isReduceMotionEnabled) ? nil : .easeInOut(duration: 0.26)
    }
}

extension Color {
    static var ground: Color { Theme.current.ground }
    static var surface: Color { Theme.current.surface }
    static var gold: Color { Theme.current.accent }
    /// The accent over a picture, which is dark in every theme.
    static var lamp: Color { Theme.current.light ? Theme.all[0].accent : Theme.current.accent }
    /// The logo's letters.
    static var ink: Color { Theme.current.light ? Color(red: 24 / 255, green: 22 / 255, blue: 18 / 255) : Color(red: 237 / 255, green: 234 / 255, blue: 227 / 255) }
}

extension View {
    /// Apple's Liquid Glass where iOS has it, its frosted material before that.
    @ViewBuilder func glass<S: Shape>(in shape: S) -> some View {
        if #available(iOS 26, *) {
            glassEffect(.regular, in: shape)
        } else {
            background(.ultraThinMaterial, in: shape).overlay(shape.stroke(Color.primary.opacity(0.12), lineWidth: 0.5))
        }
    }

    @ViewBuilder func mainButton() -> some View {
        if #available(iOS 26, *) {
            buttonStyle(.glassProminent).controlSize(.large).modifier(MainText())
        } else {
            buttonStyle(.borderedProminent).controlSize(.large).modifier(MainText())
        }
    }

    @ViewBuilder func sideButton() -> some View {
        if #available(iOS 26, *) {
            buttonStyle(.glass).controlSize(.large)
        } else {
            buttonStyle(.bordered).controlSize(.large)
        }
    }
}

/// The words of the main button, readable too while it cannot be used yet.
private struct MainText: ViewModifier {
    @Environment(\.isEnabled) private var enabled

    func body(content: Content) -> some View {
        content.foregroundStyle(!enabled ? Color.primary.opacity(0.7) : Theme.current.light ? Color.white : Color.black)
    }
}

/// A round glass button of the size a finger needs.
struct RoundButton: View {
    let icon: String
    let label: String
    var size: CGFloat = 44
    let action: () -> Void

    var body: some View {
        Button(action: action) {
            Image(systemName: icon)
                .font(.system(size: size * 0.4, weight: .semibold))
                .foregroundStyle(.white)
                .frame(width: size, height: size)
                .glass(in: Circle())
                .contentShape(Circle())
        }
        .buttonStyle(.plain)
        .accessibilityLabel(label)
    }
}

struct EmptyNote: View {
    let icon: String
    let title: String
    let text: String

    var body: some View {
        VStack(spacing: 12) {
            Image(systemName: icon).font(.system(size: 44)).foregroundStyle(.secondary)
            Text(title).font(.title3.bold())
            Text(text).foregroundStyle(.secondary).multilineTextAlignment(.center)
        }
        .padding(32)
        .frame(maxWidth: .infinity, maxHeight: .infinity)
    }
}

/// A poster, still or logo from the engine's cache, made no larger than it shows.
struct Artwork: View {
    let url: String?
    let width: CGFloat
    let fit: Bool
    /// Shows the logo's t when there is no picture.
    let mark: Bool
    @State private var image: UIImage?
    @State private var missing: Bool

    init(url: String?, width: CGFloat = 200, fit: Bool = false, mark: Bool = false) {
        self.url = url
        self.width = width
        self.fit = fit
        self.mark = mark
        _missing = State(initialValue: url?.isEmpty != false)
        // One already read is there at once, not a moment after its place.
        _image = State(initialValue: url.flatMap { Self.kept.object(forKey: Self.key($0, width)) })
    }

    private static func key(_ url: String, _ width: CGFloat) -> NSString { "\(Int(width * 3)) \(url)" as NSString }

    private static let kept: NSCache<NSString, UIImage> = {
        let c = NSCache<NSString, UIImage>()
        c.totalCostLimit = 96 * 1024 * 1024
        return c
    }()

    var body: some View {
        ZStack {
            if let image {
                Image(uiImage: image).resizable().aspectRatio(contentMode: fit ? .fit : .fill)
            } else if mark, missing {
                Mark()
            }
        }
        .task(id: url) { await load() }
        .accessibilityHidden(true)
    }

    private func load() async {
        guard let url, !url.isEmpty else {
            image = nil
            missing = true
            return
        }
        missing = false
        if Self.kept.object(forKey: Self.key(url, width)) == nil { image = nil }
        let made = await Self.read(url, width: width)
        guard !Task.isCancelled else { return }
        missing = made == nil
        if image !== made { image = made }
    }

    static func read(_ url: String, width: CGFloat) async -> UIImage? {
        let key = key(url, width)
        if let image = kept.object(forKey: key) { return image }
        let pixels = Int(width * 3)
        let data = await Engine.image(url)
        guard let made = await Task.detached(priority: .utility, operation: { data.flatMap { Self.shrink($0, to: pixels) } }).value else { return nil }
        kept.setObject(made, forKey: key, cost: Int(made.size.width * made.size.height * 4))
        return made
    }

    private static func shrink(_ data: Data, to pixels: Int) -> UIImage? {
        guard let source = CGImageSourceCreateWithData(data as CFData, nil) else { return nil }
        let options: [CFString: Any] = [
            kCGImageSourceCreateThumbnailFromImageAlways: true,
            kCGImageSourceCreateThumbnailWithTransform: true,
            kCGImageSourceShouldCacheImmediately: true,
            kCGImageSourceThumbnailMaxPixelSize: pixels * 3 / 2,
        ]
        return CGImageSourceCreateThumbnailAtIndex(source, 0, options as CFDictionary).map { UIImage(cgImage: $0) }
    }
}

/// A poster's picture, with the title until it is there.
struct PosterArt: View {
    let url: String?
    let name: String
    var width: CGFloat = 200
    var corner: CGFloat = 14

    var body: some View {
        Color.surface
            .aspectRatio(2 / 3, contentMode: .fit)
            .overlay { Text(name).font(.caption).foregroundStyle(.secondary).multilineTextAlignment(.center).padding(8) }
            .overlay { Artwork(url: url, width: width) }
            .clipShape(RoundedRectangle(cornerRadius: corner, style: .continuous))
    }
}

struct Poster: View {
    let title: Title

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            PosterArt(url: title.poster, name: title.title)
                .overlay(alignment: .bottom) {
                    if let p = title.progress, p > 0.01 { ProgressView(value: min(p, 1)).padding(6) }
                }
                .overlay(alignment: .topTrailing) {
                    if title.favorite {
                        Image(systemName: "heart.fill").font(.caption2).foregroundStyle(Color.lamp).padding(6).background(.black.opacity(0.6), in: Circle()).padding(6)
                    }
                }
            Text(title.title).font(.footnote.weight(.medium)).lineLimit(1)
            HStack {
                Text(title.year.map(String.init) ?? " ").foregroundStyle(.secondary)
                Spacer(minLength: 0)
                if let r = title.rating { Label(r, systemImage: "star.fill").labelStyle(Tight()).foregroundStyle(Color.gold) }
            }
            .font(.caption2)
        }
        .foregroundStyle(.primary)
        .accessibilityElement(children: .combine)
    }
}
