import AVFoundation
import Combine
import SwiftUI

/// What is playing, or was asked for.
struct Playing: Equatable {
    let kind: String
    let id: Int
    let title: String
    let subtitle: String?
    let art: String?

    static func channel(_ c: Channel) -> Playing { Playing(kind: "channel", id: c.channelId, title: c.name, subtitle: c.category, art: c.logo) }
    static func movie(_ t: Title) -> Playing { Playing(kind: "movie", id: t.id, title: t.title, subtitle: t.year.map(String.init), art: t.poster) }
    static func episode(_ e: Episode, of t: Title, season: Int) -> Playing {
        Playing(kind: "episode", id: e.episodeId, title: t.title, subtitle: "S\(season) E\(e.number) · \(e.title)", art: t.poster)
    }

    var live: Bool { kind == "channel" }
    func isSame(as other: Playing?) -> Bool { kind == other?.kind && id == other?.id }
    func isChannel(_ id: Int) -> Bool { live && self.id == id }
}

/// How the playing goes. Apart from `Player` because it changes several times a
/// second: only what shows it is drawn again, not the pages behind.
@MainActor final class PlayerStatus: ObservableObject {
    @Published fileprivate(set) var state: PlayerState?
    @Published fileprivate(set) var failure: String?
}

/// The one player: what it plays, where its picture shows, and its commands.
@MainActor final class Player: ObservableObject {
    static let shared = Player()

    @Published var tab = Tab.home
    @Published var addingSource = false
    @Published private(set) var now: Playing?
    /// The picture covers the screen.
    @Published private(set) var expanded = false

    /// The picture size chosen in the player's menu.
    @Published private(set) var size = "auto"

    /// Settings, opened from the first page.
    @Published var welcomeSettings = false

    /// Where Settings is, kept when a new theme draws the pages again.
    @Published var settingsPath: [Pane] = []

    let status = PlayerStatus()
    private(set) var state: PlayerState? { get { status.state } set { status.state = newValue } }
    private(set) var failure: String? { get { status.failure } set { status.failure = newValue } }

    let surface = VideoSurface()
    private var attached = false
    private var around: [Channel] = []
    private var savedAt = -1.0
    private var turn = 0
    private var listening: AnyCancellable?

    private init() {
        listening = Engine.events.sink { [weak self] event in
            MainActor.assumeIsolated { self?.received(event) }
        }
    }

    private func received(_ event: Engine.Event) {
        if event.name == "player://state", let s = try? JSONDecoder().decode(PlayerState.self, from: event.json) {
            guard now != nil else { return }
            let ended = s.phase == "ended" && state?.phase != "ended"
            state = s
            if let w = s.videoWidth, let h = s.videoHeight, h > 0 { surface.ratio = CGFloat(w) / CGFloat(h) }
            if s.phase == "playing" { failure = nil }
            UIApplication.shared.isIdleTimerDisabled = s.phase == "playing" || s.busy
            keepPlace(s, ended: ended)
            if ended, now?.kind == "episode" { playNext() } else if ended, now?.kind == "movie" { stop() }
        } else if event.name == "player://issue", let i = try? JSONDecoder().decode(PlaybackIssue.self, from: event.json) {
            if i.status == "failed" { failure = i.message }
        }
    }

    func play(_ item: Playing, among channels: [Channel] = [], version: Int? = nil, fromStart: Bool = false) {
        if item.live, !channels.isEmpty { around = channels }
        if item.isSame(as: now), failure == nil, version == nil, !fromStart {
            // Already playing, small: only made large again.
            expanded = true
            return
        }
        if let s = state { keepPlace(s, ended: false, force: true) }
        turn += 1
        let mine = turn
        now = item
        state = nil
        failure = nil
        savedAt = -1
        expanded = true
        Task {
            do {
                try? AVAudioSession.sharedInstance().setCategory(.playback, mode: .moviePlayback)
                try? AVAudioSession.sharedInstance().setActive(true)
                if !attached {
                    try await Engine.run("player_attach_layer", ["layer": surface.pointer])
                    attached = true
                }
                guard mine == turn else { return }
                try await Engine.run("player_play_item", ["item": ["kind": item.kind, "id": item.id], "variant": version, "fromStart": fromStart])
            } catch let e as EngineFailure where e.kind == "cancelled" {
                // Something else was asked for meanwhile.
            } catch {
                if mine == turn { failure = error.localizedDescription }
            }
        }
    }

    func again() { if let now { play(now) } }

    func stop() {
        if let s = state { keepPlace(s, ended: false, force: true) }
        turn += 1
        command(["type": "stop"])
        now = nil
        state = nil
        failure = nil
        show(full: false)
        UIApplication.shared.isIdleTimerDisabled = false
    }

    func command(_ c: [String: Any]) {
        Task { try? await Engine.run("player_command", ["command": c]) }
    }

    func pause() { if now != nil { command(["type": "setPaused", "paused": true]) } }
    func togglePause() { command(["type": "setPaused", "paused": state?.paused != true]) }
    func skip(_ seconds: Double) { command(["type": "seekRelative", "seconds": seconds]) }
    func seek(to seconds: Double) { command(["type": "seek", "seconds": seconds]) }
    func select(_ track: Track?, kind: String) {
        command(["type": kind == "audio" ? "selectAudio" : "selectSubtitle", "id": track.map { $0.id as Any } ?? NSNull()])
    }

    /// The engine draws a 16:9 picture, which is not the screen's shape: filling
    /// and stretching are done where it shows.
    func resize(_ to: String) {
        size = to
        surface.size = to
        command(["type": "setAspect", "aspect": to == "fill" ? "auto" : to])
    }

    /// The channel before or after this one in the list it was chosen from.
    func zap(_ step: Int) {
        guard let now, let i = around.firstIndex(where: { now.isChannel($0.id) }) else { return }
        play(.channel(around[(i + step + around.count) % around.count]))
    }

    var canZap: Bool { now?.live == true && around.count > 1 }

    /* ---------------------------------------------------------- full screen */

    func show(full: Bool) { expanded = full }

    /* -------------------------------------------------------------- history */

    /// Saves where a film or episode is, every ten seconds and when it stops.
    private func keepPlace(_ s: PlayerState, ended: Bool, force: Bool = false) {
        guard let now, !now.live, let duration = s.duration, duration > 0 else { return }
        let position = ended ? duration : s.position ?? 0
        guard position > 5, ended || force || abs(position - savedAt) >= 10 else { return }
        savedAt = position
        let input: [String: Any] = ["target": ["kind": now.kind, "id": now.id], "positionMs": position * 1000, "durationMs": duration * 1000]
        Task { try? await Engine.run("progress_set", ["input": input]) }
    }

    private func playNext() {
        guard let current = now else { return }
        Task {
            let settings: Settings? = try? await Engine.call("settings_get")
            let next: UpNext? = try? await Engine.call("episode_next", ["id": current.id])
            guard now == current else { return }
            if settings?.autoNextEpisode == true, let next {
                play(Playing(kind: "episode", id: next.episodeId, title: current.title, subtitle: next.title, art: current.art))
            } else {
                stop()
            }
        }
    }
}

/* ---------------------------------------------------------------- picture */

/// MoltenVK briefly asks for a 1x1 picture while it rebuilds its images,
/// which would stay on screen as one stretched pixel.
final class VideoLayer: CAMetalLayer {
    override var drawableSize: CGSize {
        get { super.drawableSize }
        set { if newValue.width > 1, newValue.height > 1 { super.drawableSize = newValue } }
    }
}

/// The view the engine draws into. There is one, moved to where it shows.
/// Its picture is always 16:9 and as large as the screen allows, and is only
/// scaled to fit. The engine takes its size from the layer's own bounds when it
/// starts: those of the small player would stay when made large.
final class VideoSurface: UIView {
    private let video = VideoLayer()
    private let drawn: CGSize
    /// The player's picture size; the small player always shows all of it.
    var size = "auto" { didSet { setNeedsLayout() } }
    var large = false { didSet { setNeedsLayout() } }
    /// The video's own shape.
    var ratio: CGFloat = 16 / 9 { didSet { if ratio != oldValue { setNeedsLayout() } } }

    var pointer: Int { Int(bitPattern: Unmanaged.passUnretained(video).toOpaque()) }

    init() {
        let screen = UIScreen.main.nativeBounds
        let height = min(min(screen.width, screen.height), max(screen.width, screen.height) * 9 / 16)
        drawn = CGSize(width: (height * 16 / 9).rounded(), height: height.rounded())
        super.init(frame: CGRect(x: 0, y: 0, width: 320, height: 180))
        backgroundColor = .black
        clipsToBounds = true
        isUserInteractionEnabled = false
        video.framebufferOnly = true
        video.isOpaque = true
        video.contentsScale = 1
        video.bounds = CGRect(origin: .zero, size: drawn)
        video.drawableSize = drawn
        layer.addSublayer(video)
    }

    required init?(coder: NSCoder) { fatalError("made in code only") }

    override func layoutSubviews() {
        super.layoutSubviews()
        var x = min(bounds.width / drawn.width, bounds.height / drawn.height)
        var y = x
        if large, size == "fill" {
            // The video without its black bars covers the screen.
            x = max(bounds.width / min(drawn.width, drawn.height * ratio), bounds.height / min(drawn.height, drawn.width / ratio))
            y = x
        } else if large, size == "stretch" {
            x = bounds.width / drawn.width
            y = bounds.height / drawn.height
        }
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        video.position = CGPoint(x: bounds.midX, y: bounds.midY)
        video.setAffineTransform(CGAffineTransform(scaleX: max(x, 0.001), y: max(y, 0.001)))
        CATransaction.commit()
    }
}

/// Brings the picture here while this is where it shows.
struct Picture: UIViewRepresentable {
    let active: Bool
    var large = false

    func makeUIView(context: Context) -> UIView {
        let host = UIView()
        host.backgroundColor = .black
        host.clipsToBounds = true
        return host
    }

    func updateUIView(_ host: UIView, context: Context) {
        let surface = Player.shared.surface
        guard active, surface.superview !== host else { return }
        surface.large = large
        surface.frame = host.bounds
        surface.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        host.addSubview(surface)
    }
}

/* --------------------------------------------------------------- controls */

/// Spinner, or why it does not play.
private struct PlayerNote: View {
    @EnvironmentObject private var player: Player
    @ObservedObject private var status = Player.shared.status

    var body: some View {
        if let failure = player.failure {
            VStack(spacing: 10) {
                Text(failure).font(.subheadline).multilineTextAlignment(.center)
                Button("Try again") { player.again() }.sideButton()
            }
            .padding(16)
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .background(.black.opacity(0.6))
        } else if player.state?.busy != false {
            ProgressView().controlSize(.large).tint(.white)
        }
    }
}

struct FullPlayer: View {
    @EnvironmentObject private var player: Player
    @ObservedObject private var status = Player.shared.status
    @State private var controls = true
    @State private var menu: PlayerMenu.Page?
    @State private var dragged: Double?

    var body: some View {
        ZStack {
            Color.black.ignoresSafeArea()
            Picture(active: player.expanded, large: true).ignoresSafeArea()
            Color.black.opacity(controls ? 0.35 : 0.001).ignoresSafeArea()
                .onTapGesture { withAnimation(.easeOut(duration: 0.2)) { if menu != nil { menu = nil } else { controls.toggle() } } }
                .gesture(DragGesture(minimumDistance: 40).onEnded { if $0.translation.height > 90 { leave() } })
            // In the middle of the screen, as the picture is, whatever the bars take.
            ZStack {
                PlayerNote()
                if controls, menu == nil || UIDevice.current.userInterfaceIdiom == .pad { buttons.transition(.opacity) }
            }
            .frame(maxWidth: .infinity, maxHeight: .infinity)
            .ignoresSafeArea()
            if controls { bars }
        }
        .environment(\.colorScheme, .dark)
        .tint(.lamp)
        .statusBarHidden(!controls)
        .persistentSystemOverlays(controls ? .automatic : .hidden)
        .task(id: "\(controls) \(player.state?.phase ?? "") \(dragged == nil) \(menu == nil)") {
            guard controls, menu == nil, dragged == nil, player.state?.phase == "playing" else { return }
            try? await Task.sleep(nanoseconds: 4_000_000_000)
            if !Task.isCancelled { withAnimation { controls = false } }
        }
        #if DEBUG
        .onReceive(NotificationCenter.default.publisher(for: Trial.openMenu)) { note in
            controls = true
            menu = note.object as? PlayerMenu.Page
        }
        #endif
    }

    /// Down to the small player, which keeps playing.
    private func leave() { player.show(full: false) }

    @ViewBuilder private var buttons: some View {
        if player.failure == nil, player.state?.busy == false {
            HStack(spacing: 34) {
                if player.canZap {
                    RoundButton(icon: "backward.end.fill", label: "Previous channel", size: 54) { player.zap(-1) }
                } else if player.state?.capabilities.seek == true {
                    RoundButton(icon: "gobackward.10", label: "Back 10 seconds", size: 54) { player.skip(-10) }
                }
                RoundButton(icon: player.state?.paused == true ? "play.fill" : "pause.fill", label: "Play or pause", size: 74) { player.togglePause() }
                if player.canZap {
                    RoundButton(icon: "forward.end.fill", label: "Next channel", size: 54) { player.zap(1) }
                } else if player.state?.capabilities.seek == true {
                    RoundButton(icon: "goforward.10", label: "Forward 10 seconds", size: 54) { player.skip(10) }
                }
            }
        }
    }

    private var bars: some View {
        VStack {
            HStack(spacing: 12) {
                RoundButton(icon: "chevron.down", label: "Make smaller", action: leave)
                VStack(alignment: .leading, spacing: 1) {
                    Text(player.now?.title ?? "").font(.headline).lineLimit(1)
                    if let s = player.now?.subtitle { Text(s).font(.caption).foregroundStyle(.white.opacity(0.75)).lineLimit(1) }
                }
                Spacer()
                if player.now?.live == true, player.state?.phase == "playing" {
                    Text("Live").font(.caption.bold()).padding(.horizontal, 8).padding(.vertical, 3).background(.red, in: Capsule())
                }
                RoundButton(icon: "slider.horizontal.3", label: "Player settings") {
                    withAnimation(.spring(response: 0.32, dampingFraction: 0.82)) { menu = menu == nil ? .main : nil }
                }
                RoundButton(icon: "xmark", label: "Stop") { player.stop() }
            }
            Spacer()
            if let s = player.state, s.capabilities.seek, let duration = s.duration, duration > 0 {
                let at = dragged ?? s.position ?? 0
                HStack(spacing: 12) {
                    Text(clock(at)).font(.footnote.monospacedDigit())
                    Slider(value: Binding(get: { min(at, duration) }, set: { dragged = $0 }), in: 0 ... duration) { editing in
                        if !editing, let to = dragged {
                            player.seek(to: to)
                            Task {
                                // Until the player says where it is now.
                                try? await Task.sleep(nanoseconds: 700_000_000)
                                dragged = nil
                            }
                        }
                    }
                    .accessibilityLabel("Position")
                    Text(clock(duration)).font(.footnote.monospacedDigit())
                }
                .padding(.horizontal, 18).padding(.vertical, 8)
                .glass(in: Capsule())
            }
        }
        .foregroundStyle(.white)
        .padding(.horizontal, 18).padding(.vertical, 12)
        .overlay(alignment: .topTrailing) {
            if menu != nil {
                PlayerMenu(page: $menu)
                    .padding(.top, 68).padding(.trailing, 18).padding(.bottom, 12)
                    .transition(.scale(scale: 0.2, anchor: .topTrailing).combined(with: .opacity))
            }
        }
        .transition(.opacity)
    }

    private func clock(_ seconds: Double) -> String {
        let s = Int(max(seconds, 0))
        return s >= 3600 ? String(format: "%d:%02d:%02d", s / 3600, s / 60 % 60, s % 60) : String(format: "%d:%02d", s / 60, s % 60)
    }
}

/// What plays, small above the menu. Its place stays while the player is large,
/// so nothing on the page moves when it comes back down.
private struct MiniPlayer: ViewModifier {
    @EnvironmentObject private var player: Player
    @ObservedObject private var status = Player.shared.status
    let tab: Tab

    func body(content: Content) -> some View {
        content.safeAreaInset(edge: .bottom) {
            if let now = player.now, player.tab == tab {
                HStack(spacing: 12) {
                    Picture(active: !player.expanded).frame(width: 80, height: 45).clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                    VStack(alignment: .leading, spacing: 1) {
                        Text(now.title).font(.subheadline.weight(.semibold)).lineLimit(1)
                        if let s = now.subtitle { Text(s).font(.caption).foregroundStyle(.secondary).lineLimit(1) }
                    }
                    Spacer(minLength: 0)
                    Button(player.state?.paused == true ? "Play" : "Pause", systemImage: player.state?.paused == true ? "play.fill" : "pause.fill") { player.togglePause() }
                        .labelStyle(.iconOnly).frame(width: 40, height: 44)
                    Button("Stop", systemImage: "xmark") { player.stop() }.labelStyle(.iconOnly).frame(width: 40, height: 44)
                }
                .foregroundStyle(.primary)
                .padding(8)
                .contentShape(Rectangle())
                .onTapGesture { player.show(full: true) }
                .glass(in: RoundedRectangle(cornerRadius: 20, style: .continuous))
                .padding(.horizontal, 12).padding(.bottom, 8)
            }
        }
    }
}

extension View {
    func miniPlayer(on tab: Tab) -> some View { modifier(MiniPlayer(tab: tab)) }
}
