import ImageIO
import SwiftUI

extension Color {
    static let ground = Color(red: 11 / 255, green: 12 / 255, blue: 16 / 255)
    static let gold = Color(red: 201 / 255, green: 165 / 255, blue: 106 / 255)
}

extension View {
    /// Apple's Liquid Glass where iOS has it, its frosted material before that.
    @ViewBuilder func glass<S: Shape>(in shape: S) -> some View {
        if #available(iOS 26, *) {
            glassEffect(.regular, in: shape)
        } else {
            background(.ultraThinMaterial, in: shape).overlay(shape.stroke(.white.opacity(0.12), lineWidth: 0.5))
        }
    }

    @ViewBuilder func mainButton() -> some View {
        if #available(iOS 26, *) {
            buttonStyle(.glassProminent).controlSize(.large).foregroundStyle(.black)
        } else {
            buttonStyle(.borderedProminent).controlSize(.large).foregroundStyle(.black)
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
    var width: CGFloat = 200
    var fit = false
    @State private var image: UIImage?

    private static let kept: NSCache<NSString, UIImage> = {
        let c = NSCache<NSString, UIImage>()
        c.totalCostLimit = 96 * 1024 * 1024
        return c
    }()

    var body: some View {
        ZStack {
            if let image {
                Image(uiImage: image).resizable().aspectRatio(contentMode: fit ? .fit : .fill)
            }
        }
        .task(id: url) { await load() }
        .accessibilityHidden(true)
    }

    private func load() async {
        image = nil
        guard let url, !url.isEmpty else { return }
        let pixels = Int(width * 3)
        let key = "\(pixels) \(url)" as NSString
        if let kept = Self.kept.object(forKey: key) {
            image = kept
            return
        }
        guard let data = await Engine.image(url), !Task.isCancelled else { return }
        let made = await Task.detached(priority: .utility) { Self.shrink(data, to: pixels) }.value
        guard let made, !Task.isCancelled else { return }
        Self.kept.setObject(made, forKey: key, cost: Int(made.size.width * made.size.height * 4))
        image = made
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

struct Poster: View {
    let title: Title

    var body: some View {
        VStack(alignment: .leading, spacing: 6) {
            Color.white.opacity(0.07)
                .aspectRatio(2 / 3, contentMode: .fit)
                .overlay { Text(title.title).font(.caption).foregroundStyle(.secondary).multilineTextAlignment(.center).padding(8) }
                .overlay { Artwork(url: title.poster) }
                .overlay(alignment: .bottom) {
                    if let p = title.progress, p > 0.01 { ProgressView(value: min(p, 1)).padding(6) }
                }
                .clipShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
            Text(title.title).font(.footnote.weight(.medium)).lineLimit(1)
            Text(title.year.map(String.init) ?? " ").font(.caption2).foregroundStyle(.secondary)
        }
        .foregroundStyle(.white)
        .accessibilityElement(children: .combine)
    }
}
