import SwiftUI

/// A picture for a wide place, and whether it is wide itself. Sources often
/// give a poster as the backdrop: cut to a strip it shows half a face.
struct WidePicture {
    let image: UIImage
    let wide: Bool

    static func read(backdrop: String?, poster: String?, width: CGFloat) async -> WidePicture? {
        var tall: UIImage?
        for url in [backdrop, poster] {
            guard let url, !url.isEmpty, let image = await Artwork.read(url, width: width) else { continue }
            if image.size.width > image.size.height * 1.25 { return WidePicture(image: image, wide: true) }
            tall = tall ?? image
        }
        return tall.map { WidePicture(image: $0, wide: false) }
    }
}

/// Fills its place and, when it is too high for it, keeps what is near its top:
/// that is where faces are (22 %, as on Windows).
struct TopFill: View {
    let image: UIImage

    var body: some View {
        GeometryReader { place in
            let scale = max(place.size.width / max(image.size.width, 1), place.size.height / max(image.size.height, 1))
            let size = CGSize(width: image.size.width * scale, height: image.size.height * scale)
            Image(uiImage: image).resizable()
                .frame(width: size.width, height: size.height)
                .offset(x: (place.size.width - size.width) / 2, y: (place.size.height - size.height) * 0.22)
                .frame(width: place.size.width, height: place.size.height, alignment: .topLeading)
                .clipped()
        }
        .allowsHitTesting(false)
        .accessibilityHidden(true)
    }
}

/// A poster as a wash of its colours.
struct Wash: View {
    let image: UIImage

    var body: some View {
        Color.clear
            .overlay { Image(uiImage: image).resizable().scaledToFill().scaleEffect(1.2).blur(radius: 44).saturation(1.35).opacity(0.7) }
            .clipped()
            .allowsHitTesting(false)
            .accessibilityHidden(true)
    }
}

/// A wide picture, or the whole poster on its own colours.
struct Banner: View {
    let backdrop: String?
    let poster: String?
    var width: CGFloat = 500
    @State private var picture: WidePicture?

    var body: some View {
        ZStack {
            Color.primary.opacity(0.06)
            if let p = picture {
                if p.wide {
                    TopFill(image: p.image)
                } else {
                    Wash(image: p.image)
                    Image(uiImage: p.image).resizable().scaledToFit().clipShape(RoundedRectangle(cornerRadius: 8, style: .continuous)).padding(.vertical, 10)
                }
            }
        }
        .clipped()
        .allowsHitTesting(false)
        .accessibilityHidden(true)
        .task(id: [backdrop, poster]) { picture = await WidePicture.read(backdrop: backdrop, poster: poster, width: width) }
    }
}

/// The large banner at the top of Home, as on Windows: it runs under the top of
/// the screen, goes on by itself, and is swiped to another title.
struct Hero: View {
    let items: [DiscoverItem]
    let screen: CGSize
    /// What the clock and, on an iPad, the tabs cover.
    let top: CGFloat
    /// An iPhone on its side keeps the page off its edges: the picture fades out before them.
    let inset: Bool
    /// Nothing else is in front of it.
    let seen: Bool
    @EnvironmentObject private var look: Look
    @State private var index = 0

    private var current: Int { min(index, items.count - 1) }
    private var roomy: Bool { screen.width >= 700 }
    private var height: CGFloat { roomy ? min(max(screen.height * 0.6, 360), 640) : top + 510 }

    var body: some View {
        ZStack {
            ForEach(Array(items.enumerated()), id: \.element.key) { i, item in
                let on = i == current
                Slide(item: item, size: CGSize(width: screen.width, height: height), top: top, inset: inset, roomy: roomy, near: on || i == (current + 1) % items.count)
                    .opacity(on ? 1 : 0)
                    .allowsHitTesting(on)
                    .accessibilityHidden(!on)
                    .zIndex(on ? 1 : 0)
            }
        }
        .frame(width: screen.width, height: height)
        .overlay(alignment: .bottomLeading) { if items.count > 1 { dots } }
        .contentShape(Rectangle())
        .simultaneousGesture(DragGesture(minimumDistance: 30).onEnded { drag in
            let x = drag.translation.width
            if abs(x) > 50, abs(x) > abs(drag.translation.height) * 1.5 { go(current + (x < 0 ? 1 : -1)) }
        })
        .task(id: "\(current) \(seen) \(items.count)") {
            guard seen, items.count > 1, look.motion != nil else { return }
            try? await Task.sleep(nanoseconds: 9_000_000_000)
            if !Task.isCancelled { go(current + 1) }
        }
        .dynamicTypeSize(...DynamicTypeSize.xxLarge)
    }

    private func go(_ to: Int) {
        withAnimation(look.motion == nil ? nil : .easeOut(duration: 0.7)) { index = (to + items.count) % items.count }
    }

    private var dots: some View {
        HStack(spacing: 0) {
            ForEach(items.indices, id: \.self) { i in
                Button { go(i) } label: {
                    Capsule().fill(i == current ? Color.gold : Color.primary.opacity(0.3)).frame(width: i == current ? 30 : 8, height: 8)
                        .padding(.horizontal, 4).frame(height: 36).contentShape(Rectangle())
                }
                .buttonStyle(.plain)
                .accessibilityLabel(items[i].title)
                .accessibilityAddTraits(i == current ? .isSelected : [])
            }
        }
        .padding(.leading, roomy ? 24 : 12).padding(.bottom, 4)
    }
}

private struct Slide: View {
    let item: DiscoverItem
    let size: CGSize
    let top: CGFloat
    let inset: Bool
    let roomy: Bool
    /// Shown, or next: its picture is read.
    let near: Bool
    @EnvironmentObject private var player: Player
    @State private var picture: WidePicture?
    @State private var favorite: Bool?

    /// An iPhone held sideways: little room for the words.
    private var low: Bool { size.height < 420 }

    /// Why this title is here, as on Windows.
    private var reason: String {
        if item.play != nil { return "Continue watching" }
        if item.rating != nil { return "Top rated in your library" }
        return item.kind == "series" ? "New series in your library" : "New movie in your library"
    }

    private var facts: String {
        var all: [String] = item.genres.prefix(2).map { $0 }
        if let year = item.year { all.insert(String(year), at: 0) }
        if let time = item.runtimeMin.flatMap({ duration($0) }) { all.append(time) }
        return all.joined(separator: " · ")
    }

    var body: some View {
        ZStack {
            art
            if roomy { beside } else { below }
        }
        .frame(width: size.width, height: size.height)
        .clipped()
        .task(id: near) {
            if near, picture == nil { picture = await WidePicture.read(backdrop: item.backdrop, poster: item.poster, width: 500) }
        }
    }

    private var art: some View {
        ZStack(alignment: .top) {
            Color.ground
            if let p = picture {
                if !p.wide {
                    Wash(image: p.image)
                } else if roomy {
                    TopFill(image: p.image)
                } else {
                    TopFill(image: p.image).frame(height: top + 270)
                        .overlay { LinearGradient(stops: [.init(color: .ground.opacity(0), location: 0.45), .init(color: .ground, location: 1)], startPoint: .top, endPoint: .bottom) }
                }
            }
            if roomy {
                LinearGradient(stops: [.init(color: .ground.opacity(0.95), location: 0), .init(color: .ground.opacity(0.8), location: 0.34),
                                       .init(color: .ground.opacity(0.22), location: 0.68), .init(color: .ground.opacity(0.06), location: 1)],
                               startPoint: .leading, endPoint: .trailing)
            }
            if inset {
                LinearGradient(stops: [.init(color: .ground, location: 0), .init(color: .ground.opacity(0), location: 0.06),
                                       .init(color: .ground.opacity(0), location: 0.84), .init(color: .ground, location: 1)],
                               startPoint: .leading, endPoint: .trailing)
            }
            LinearGradient(stops: [.init(color: .ground.opacity(0), location: 0.5), .init(color: .ground.opacity(0.7), location: 0.8), .init(color: .ground, location: 1)],
                           startPoint: .top, endPoint: .bottom)
        }
        .allowsHitTesting(false)
    }

    /// An iPad: the words at the left, the poster at the right.
    private var beside: some View {
        HStack(spacing: 40) {
            words(lines: low ? 0 : 3)
                .frame(maxWidth: size.width < 900 ? 620 : min(620, size.width * 0.56), alignment: .leading)
                .frame(maxWidth: size.width < 900 ? .infinity : nil, alignment: .leading)
            if size.width >= 900 {
                Spacer(minLength: 0)
                if item.poster != nil {
                    let width = min(max(size.width * 0.16, 170), 230)
                    PosterArt(url: item.poster, name: item.title).frame(width: width)
                        .shadow(color: .black.opacity(0.5), radius: 24, y: 14)
                        .padding(.trailing, size.width * 0.04)
                }
            }
        }
        .padding(.horizontal, 28)
        .padding(.top, top + 40).padding(.bottom, 44)
        .frame(maxHeight: .infinity)
    }

    /// An iPhone: the picture above, the words under it.
    private var below: some View {
        VStack(alignment: .leading, spacing: 0) {
            Spacer(minLength: 0)
            if let p = picture, !p.wide {
                Image(uiImage: p.image).resizable().scaledToFit().frame(height: 196)
                    .clipShape(RoundedRectangle(cornerRadius: 14, style: .continuous))
                    .shadow(color: .black.opacity(0.45), radius: 18, y: 10)
                    .frame(maxWidth: .infinity).padding(.bottom, 18)
                    .accessibilityHidden(true)
            }
            words(lines: picture?.wide == false ? 0 : 2)
        }
        .padding(.horizontal, 16).padding(.bottom, 46)
    }

    private func words(lines: Int) -> some View {
        VStack(alignment: .leading, spacing: 10) {
            HStack(spacing: 8) {
                Rectangle().fill(Color.gold.opacity(0.7)).frame(width: 24, height: 1)
                Text(reason.uppercased()).font(.caption2.weight(.semibold)).tracking(1.6).foregroundStyle(Color.gold).lineLimit(1)
            }
            Text(item.title).font(.system(size: low ? 30 : roomy ? 46 : 32, weight: .bold)).tracking(-0.8).lineLimit(low ? 1 : 2).minimumScaleFactor(0.7)
                .accessibilityAddTraits(.isHeader)
            HStack(spacing: 8) {
                if let r = item.rating {
                    Label(r.text, systemImage: "star.fill").labelStyle(Tight()).fontWeight(.semibold).foregroundStyle(Color.gold)
                }
                if !facts.isEmpty { Text(facts).foregroundStyle(Color.primary.opacity(0.8)) }
            }
            .font(.subheadline).lineLimit(1)
            if item.play != nil, let s = item.subtitle { Text(s).font(.subheadline).foregroundStyle(.secondary).lineLimit(1) }
            if lines > 0, let o = item.overview, !o.isEmpty {
                Text(o).font(.subheadline).foregroundStyle(Color.primary.opacity(0.8)).lineLimit(lines).lineSpacing(2).padding(.top, 2)
            }
            if roomy, lines > 0, !item.cast.isEmpty {
                Text("Starring \(item.cast.joined(separator: ", "))").font(.footnote).foregroundStyle(.secondary).lineLimit(1)
            }
            if item.play != nil, let p = item.progress { ProgressView(value: min(max(p, 0), 1)).frame(maxWidth: 280) }
            buttons.padding(.top, 8)
        }
    }

    private var buttons: some View {
        HStack(spacing: 10) {
            if item.play != nil {
                Button { player.resume(item) } label: { Label("Resume", systemImage: "play.fill").lineLimit(1).fixedSize() }.mainButton()
            } else if item.kind == "movie" {
                Button { player.play(.movie(item.asTitle, file: Downloads.shared.file("movie", item.id))) } label: { Label("Play", systemImage: "play.fill").lineLimit(1).fixedSize() }.mainButton()
            } else {
                NavigationLink(value: item.asTitle) { Label("Episodes", systemImage: "list.and.film").lineLimit(1).fixedSize() }.mainButton()
            }
            NavigationLink(value: item.asTitle) { Text("More info").lineLimit(1).fixedSize() }.sideButton()
            let saved = favorite ?? item.favorite
            Button(saved ? "Remove from favourites" : "Add to favourites", systemImage: saved ? "heart.fill" : "heart") {
                Task {
                    if let on: Bool = try? await Engine.call("favorite_toggle", ["target": ["kind": item.kind, "id": item.id]]) { favorite = on }
                }
            }
            .labelStyle(.iconOnly)
            .sideButton()
        }
    }
}

/// An icon close to its words.
struct Tight: LabelStyle {
    func makeBody(configuration: Configuration) -> some View {
        HStack(spacing: 3) {
            configuration.icon.imageScale(.small)
            configuration.title.monospacedDigit()
        }
    }
}

/// "1 h 52 min".
func duration(_ minutes: Int) -> String? {
    guard minutes > 0 else { return nil }
    let h = minutes / 60, m = minutes % 60
    return h == 0 ? "\(m) min" : m == 0 ? "\(h) h" : "\(h) h \(m) min"
}

extension Player {
    /// Goes on with the film or episode a card stands for.
    func resume(_ item: DiscoverItem) {
        guard let p = item.play else { return }
        play(Playing(kind: p.kind, id: p.id, title: item.title, subtitle: item.subtitle ?? item.year.map(String.init), art: item.poster,
                     file: Downloads.shared.file(p.kind, p.id),
                     language: item.kind == "series" ? UserDefaults.standard.string(forKey: "series-language.\(item.id)") : nil))
    }
}
