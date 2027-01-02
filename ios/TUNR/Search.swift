import SwiftUI

/// How far a page has been scrolled. At its top the search is under the title,
/// and leaves with it; further down it waits at the bottom of the screen.
@MainActor final class Scrolled: ObservableObject {
    /// Apart, because it changes with every frame: only the top of the page follows it.
    final class Moved: ObservableObject { @Published fileprivate(set) var y: CGFloat = 0 }

    @Published private(set) var down = false
    /// Being typed in at the bottom: it stays there while what it finds comes in at the top.
    @Published var typing = false
    let moved = Moved()
    private weak var view: UIScrollView?
    private var watch: NSKeyValueObservation?

    var low: Bool { down || typing }

    func follow(_ v: UIScrollView) {
        guard v !== view else { return }
        view = v
        watch = v.observe(\.contentOffset) { [weak self] v, _ in
            MainActor.assumeIsolated {
                // A finger is followed at once. Anything else may come while the page
                // is being drawn, when nothing may change.
                if v.isTracking || v.isDecelerating { self?.read(v) } else { DispatchQueue.main.async { self?.read(v) } }
            }
        }
        DispatchQueue.main.async { [weak self] in self?.read(v) }
    }

    /// Nothing is there to scroll.
    func top() {
        view = nil
        watch = nil
        set(0)
    }

    private func read(_ v: UIScrollView) {
        guard v === view, v.window != nil else { return }
        set(v.contentOffset.y + v.adjustedContentInset.top)
    }

    private func set(_ y: CGFloat) {
        let y = min(y, 160)
        if moved.y != y { moved.y = y }
        // Not the same place both ways, or it would flicker there.
        let now = y > (down ? 30 : 50)
        if now != down { down = now }
    }
}

/// Inside what a page scrolls: finds what scrolls it.
struct ScrollProbe: UIViewRepresentable {
    let scrolled: Scrolled

    final class Probe: UIView {
        var scrolled: Scrolled?

        override func didMoveToWindow() {
            super.didMoveToWindow()
            guard window != nil else { return }
            var v = superview
            while let s = v, !(s is UIScrollView) { v = s.superview }
            if let s = v as? UIScrollView { scrolled?.follow(s) }
        }
    }

    func makeUIView(context: Context) -> Probe {
        let p = Probe()
        p.isUserInteractionEnabled = false
        p.scrolled = scrolled
        return p
    }

    func updateUIView(_ p: Probe, context: Context) {}
}

private struct SearchField: View {
    @Binding var text: String
    let prompt: String
    @FocusState.Binding var on: Bool

    var body: some View {
        HStack(spacing: 8) {
            Image(systemName: "magnifyingglass").foregroundStyle(.secondary).accessibilityHidden(true)
            TextField(prompt, text: $text)
                .focused($on)
                .autocorrectionDisabled()
                .textInputAutocapitalization(.never)
                .submitLabel(.search)
            if !text.isEmpty {
                Button("Clear", systemImage: "xmark.circle.fill") { text = "" }
                    .labelStyle(.iconOnly).foregroundStyle(.secondary).frame(width: 32, height: 44).contentShape(Rectangle())
            }
        }
        .padding(.leading, 16).padding(.trailing, text.isEmpty ? 16 : 6)
        .frame(height: SearchPlace.field)
        .contentShape(Capsule())
        .onTapGesture { on = true }
        .glass(in: Capsule())
    }
}

enum SearchPlace {
    static let field: CGFloat = 44
    /// What the search takes at the top of a page, and at its bottom.
    static let room: CGFloat = 60
}

/// The top of a page: the search, then what the page adds. It leaves with the page.
struct PageTop<More: View>: View {
    @Binding var text: String
    let prompt: String
    @ObservedObject var scrolled: Scrolled
    @ViewBuilder let more: More
    @ObservedObject private var moved: Scrolled.Moved
    @FocusState private var on: Bool

    init(text: Binding<String>, prompt: String, scrolled: Scrolled, @ViewBuilder more: () -> More) {
        _text = text
        self.prompt = prompt
        self.scrolled = scrolled
        moved = scrolled.moved
        self.more = more()
    }

    var body: some View {
        let y = moved.y
        VStack(spacing: 0) {
            SearchField(text: $text, prompt: prompt, on: $on)
                .padding(.horizontal, 16).padding(.top, 4)
                .frame(height: SearchPlace.room, alignment: .top)
                .opacity(scrolled.typing ? 0 : 1 - max(0, y) / 44)
                .allowsHitTesting(!scrolled.low)
                .accessibilityHidden(scrolled.low)
            more
                .opacity(1 - max(0, y - SearchPlace.room + 10) / 40)
                .allowsHitTesting(y < 80)
                .accessibilityHidden(y > 90)
        }
        .offset(y: -y)
    }
}

/// The same search at the bottom, above what plays, and above the keyboard.
private struct SearchBelow: ViewModifier {
    @Binding var text: String
    let prompt: String
    let here: Bool
    @ObservedObject var scrolled: Scrolled
    @EnvironmentObject private var look: Look
    @FocusState private var on: Bool
    /// The top of the keyboard in the window, or none.
    @State private var keyboard: CGFloat?

    func body(content: Content) -> some View {
        content
            .overlay {
                GeometryReader { place in
                    let bottom = place.frame(in: .global).maxY
                    VStack {
                        Spacer(minLength: 0)
                        if here, scrolled.low {
                            SearchField(text: $text, prompt: prompt, on: $on)
                                .frame(maxWidth: UIDevice.current.userInterfaceIdiom == .pad ? 380 : 560)
                                .padding(.horizontal, 16).padding(.bottom, 8)
                                .offset(y: on ? min(0, (keyboard ?? bottom) - bottom) : 0)
                                .transition(.move(edge: .bottom).combined(with: .opacity))
                        }
                    }
                    .frame(maxWidth: .infinity)
                }
                .ignoresSafeArea(.keyboard)
                .animation(look.motion, value: scrolled.low)
                .animation(look.motion, value: keyboard)
            }
            .onChange(of: on) { scrolled.typing = $0 }
            .onChange(of: here) { if !$0 { on = false } }
            .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardWillChangeFrameNotification)) { note in
                guard let frame = note.userInfo?[UIResponder.keyboardFrameEndUserInfoKey] as? CGRect,
                      let window = UIApplication.shared.connectedScenes.compactMap({ ($0 as? UIWindowScene)?.keyWindow }).first else { return }
                let top = window.convert(frame, from: window.screen.coordinateSpace).minY
                keyboard = top < window.bounds.height ? top : nil
            }
            .onReceive(NotificationCenter.default.publisher(for: UIResponder.keyboardWillHideNotification)) { _ in keyboard = nil }
    }
}

/// With the title gone, only the sidebar's button is left up there: no bar behind it.
private struct BareTop: ViewModifier {
    @ObservedObject var scrolled: Scrolled

    func body(content: Content) -> some View {
        Group {
            if #available(iOS 26, *) { content.scrollEdgeEffectHidden(true, for: .top) } else { content }
        }
        .toolbarBackground(.hidden, for: .navigationBar)
        .overlay(alignment: .top) {
            // Keeps the clock readable over posters.
            let high = UIApplication.shared.connectedScenes.compactMap { ($0 as? UIWindowScene)?.keyWindow }.first?.safeAreaInsets.top ?? 0
            if scrolled.down, high > 0 {
                LinearGradient(colors: [Color.ground.opacity(0.85), Color.ground.opacity(0)], startPoint: .top, endPoint: .bottom)
                    .frame(height: high + 12).ignoresSafeArea(edges: .top).allowsHitTesting(false)
            }
        }
    }
}

extension View {
    func bareTop(_ scrolled: Scrolled) -> some View { modifier(BareTop(scrolled: scrolled)) }
    func searchBelow(text: Binding<String>, prompt: String, here: Bool, scrolled: Scrolled) -> some View {
        modifier(SearchBelow(text: text, prompt: prompt, here: here, scrolled: scrolled))
    }
}
