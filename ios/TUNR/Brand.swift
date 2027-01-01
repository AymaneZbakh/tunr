import SwiftUI

/// The TUNR logo, drawn from the same strokes as on Windows (src/app/Logo.tsx),
/// in the order a hand would draw them.
private enum Stroke: CaseIterable {
    case stem, needle, u, n, r

    /// When the intro draws it, and for how long, in seconds.
    var at: Double { ([.stem: 0, .needle: 0.26, .u: 0.42, .n: 0.56, .r: 0.7] as [Stroke: Double])[self]! }
    var lasts: Double { ([.stem: 0.42, .needle: 0.42, .u: 0.38, .n: 0.38, .r: 0.36] as [Stroke: Double])[self]! }

    var path: Path {
        func at(_ x: CGFloat, _ y: CGFloat) -> CGPoint { CGPoint(x: x, y: y) }
        return Path { p in
            switch self {
            case .stem:
                p.move(to: at(32, 14))
                p.addLine(to: at(32, 114))
                p.addRelativeArc(center: at(66, 114), radius: 34, startAngle: .degrees(180), delta: .degrees(-90))
                p.addLine(to: at(78, 148))
            case .needle:
                p.move(to: at(4, 72))
                p.addLine(to: at(78, 72))
            case .u:
                p.move(to: at(180, 60))
                p.addLine(to: at(180, 160))
                p.move(to: at(112, 60))
                p.addLine(to: at(112, 114))
                p.addRelativeArc(center: at(146, 114), radius: 34, startAngle: .degrees(180), delta: .degrees(-180))
            case .n:
                p.move(to: at(222, 160))
                p.addLine(to: at(222, 60))
                p.move(to: at(222, 106))
                p.addRelativeArc(center: at(256, 106), radius: 34, startAngle: .degrees(180), delta: .degrees(180))
                p.addLine(to: at(290, 160))
            case .r:
                p.move(to: at(332, 160))
                p.addLine(to: at(332, 60))
                p.move(to: at(332, 106))
                p.addRelativeArc(center: at(366, 106), radius: 34, startAngle: .degrees(180), delta: .degrees(90))
                p.addLine(to: at(384, 72))
            }
        }
    }
}

/// Some of the logo's strokes in a box as high as asked.
private struct StrokeShape: Shape {
    let stroke: Stroke

    func path(in rect: CGRect) -> Path {
        let scale = rect.height / 146
        return stroke.path.applying(CGAffineTransform(translationX: -4, y: -14).concatenating(CGAffineTransform(scaleX: scale, y: scale)))
    }
}

/// The name as its logo.
struct Wordmark: View {
    let height: CGFloat
    /// The strokes are there: always, but as the intro begins.
    private let drawn: Bool
    private let animated: Bool

    init(height: CGFloat, drawn: Bool = true, animated: Bool = false) {
        self.height = height
        self.drawn = drawn
        self.animated = animated
    }

    var body: some View {
        ZStack {
            ForEach(Stroke.allCases, id: \.self) { s in
                StrokeShape(stroke: s)
                    .trim(from: 0, to: drawn ? 1 : 0)
                    .stroke(s == .needle ? Color.gold : Color.ink, lineWidth: height * 24 / 146)
                    .animation(animated ? .easeOut(duration: s.lasts).delay(s.at) : nil, value: drawn)
            }
        }
        .frame(width: height * 380 / 146, height: height)
        .accessibilityElement()
        .accessibilityLabel("TUNR")
    }
}

/// Its t alone, where a channel has no logo.
struct Mark: View {
    var height: CGFloat = 18

    var body: some View {
        ZStack {
            StrokeShape(stroke: .stem).stroke(Color.ink, lineWidth: height * 24 / 146)
            StrokeShape(stroke: .needle).stroke(Color.gold, lineWidth: height * 24 / 146)
        }
        .frame(width: height * 74 / 146, height: height)
        .opacity(0.7)
        .accessibilityHidden(true)
    }
}

/// The brand's warm light behind its logo.
struct Glow: View {
    var body: some View {
        RadialGradient(colors: [Color.gold.opacity(0.2), .clear], center: .center, startRadius: 0, endRadius: 260).accessibilityHidden(true)
    }
}

/// Once as TUNR opens: the logo draws itself, then leaves to the app, which has
/// been loading behind it. A tap skips it; with less motion it only fades.
struct Intro: View {
    let done: () -> Void
    @EnvironmentObject private var look: Look
    @State private var drawn = false
    @State private var leaving = false

    var body: some View {
        ZStack {
            Color.ground
            Glow().opacity(drawn ? 1 : 0).animation(.easeOut(duration: 0.9).delay(0.6), value: drawn)
            Wordmark(height: 78, drawn: drawn || look.motion == nil, animated: look.motion != nil).scaleEffect(leaving && look.motion != nil ? 1.06 : 1)
        }
        .ignoresSafeArea()
        .opacity(leaving ? 0 : 1)
        .contentShape(Rectangle())
        .onTapGesture(perform: leave)
        .task {
            // Its first picture, before anything moves.
            try? await Task.sleep(nanoseconds: 60_000_000)
            drawn = true
            try? await Task.sleep(nanoseconds: look.motion == nil ? 500_000_000 : 1_450_000_000)
            leave()
        }
        .accessibilityHidden(true)
    }

    private func leave() {
        guard !leaving else { return }
        withAnimation(.easeInOut(duration: 0.42)) { leaving = true }
        Task {
            try? await Task.sleep(nanoseconds: 440_000_000)
            done()
        }
    }
}
