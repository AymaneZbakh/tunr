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
    func isChannel(_ id: Int) -> Bool { live && self.id == id }
}

/// The one player: what it plays, where its picture shows, and its commands.
@MainActor final class Player: ObservableObject {
    static let shared = Player()

    @Published var tab = Tab.home
    @Published var addingSource = false
    @Published private(set) var now: Playing?
    @Published private(set) var state: PlayerState?
    @Published private(set) var failure: String?
    /// The picture covers the screen.
    @Published private(set) var expanded = false

    let surface = VideoSurface()
    private var attached = false
    private var around: [Channel] = []
    /// Full screen only because the phone was turned: turning back leaves it.
    private var turnedOpen = false
    private var savedAt = -1.0
    private var turn = 0
    private var listening: AnyCancellable?

    /// The picture sits at the top of Live TV.
    var inline: Bool { now?.live == true && !expanded && tab == .live }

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
            if s.phase == "playing" { failure = nil }
            UIApplication.shared.isIdleTimerDisabled = s.phase == "playing" || s.busy
            keepPlace(s, ended: ended)
            if ended, now?.kind == "episode" { playNext() } else if ended, now?.kind == "movie" { stop() }
        } else if event.name == "player://issue", let i = try? JSONDecoder().decode(PlaybackIssue.self, from: event.json) {
            if i.status == "failed" { failure = i.message }
        }
    }

    func play(_ item: Playing, among channels: [Channel] = [], version: Int? = nil, fromStart: Bool = false) {
        if let s = state { keepPlace(s, ended: false, force: true) }
        turn += 1
        let mine = turn
        if item.live, !channels.isEmpty { around = channels }
        now = item
        state = nil
        failure = nil
        savedAt = -1
        if !item.live { show(full: true) }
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

    /// The channel before or after this one in the list it was chosen from.
    func zap(_ step: Int) {
        guard let now, let i = around.firstIndex(where: { now.isChannel($0.id) }) else { return }
        play(.channel(around[(i + step + around.count) % around.count]))
    }

    var canZap: Bool { now?.live == true && around.count > 1 }

    /* ---------------------------------------------------------- full screen */

    func show(full: Bool) {
        turnedOpen = false
        withAnimation(.snappy) { expanded = full }
    }

    func turned(wide: Bool) {
        guard UIDevice.current.userInterfaceIdiom == .phone else { return }
        if wide, inline {
            withAnimation(.snappy) { expanded = true }
            turnedOpen = true
        } else if !wide, turnedOpen {
            show(full: false)
        }
    }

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
/// Its picture is always 16:9 and as large as the screen allows, so that
/// turning the phone only scales it.
final class VideoSurface: UIView {
    private let video = VideoLayer()

    var pointer: Int { Int(bitPattern: Unmanaged.passUnretained(video).toOpaque()) }

    init() {
        super.init(frame: CGRect(x: 0, y: 0, width: 320, height: 180))
        backgroundColor = .black
        clipsToBounds = true
        isUserInteractionEnabled = false
        video.framebufferOnly = true
        video.isOpaque = true
        let screen = UIScreen.main.nativeBounds
        let height = min(min(screen.width, screen.height), max(screen.width, screen.height) * 9 / 16)
        video.drawableSize = CGSize(width: (height * 16 / 9).rounded(), height: height.rounded())
        layer.addSublayer(video)
    }

    required init?(coder: NSCoder) { fatalError("made in code only") }

    override func layoutSubviews() {
        super.layoutSubviews()
        let width = min(bounds.width, bounds.height * 16 / 9)
        CATransaction.begin()
        CATransaction.setDisableActions(true)
        video.frame = CGRect(x: (bounds.width - width) / 2, y: (bounds.height - width * 9 / 16) / 2, width: width, height: width * 9 / 16)
        CATransaction.commit()
    }
}

/// Brings the picture here for as long as this shows.
struct Picture: UIViewRepresentable {
    func makeUIView(context: Context) -> UIView {
        let host = UIView()
        host.backgroundColor = .black
        let surface = Player.shared.surface
        surface.frame = host.bounds
        surface.autoresizingMask = [.flexibleWidth, .flexibleHeight]
        host.addSubview(surface)
        return host
    }

    func updateUIView(_ host: UIView, context: Context) {}
}

/* --------------------------------------------------------------- controls */

/// Spinner, or why it does not play.
private struct PlayerNote: View {
    @EnvironmentObject private var player: Player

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

/// The channel at the top of Live TV.
struct InlinePlayer: View {
    @EnvironmentObject private var player: Player
    @State private var controls = true

    var body: some View {
        VStack(spacing: 0) {
            Picture()
                .aspectRatio(16 / 9, contentMode: .fit)
                .overlay { Color.black.opacity(0.001).onTapGesture { withAnimation { controls.toggle() } } }
                .overlay { PlayerNote() }
                .overlay {
                    if controls, player.failure == nil {
                        if player.state?.busy == false {
                            RoundButton(icon: player.state?.paused == true ? "play.fill" : "pause.fill", label: "Play or pause", size: 60) { player.togglePause() }
                        }
                    }
                }
                .overlay(alignment: .topTrailing) {
                    if controls {
                        HStack(spacing: 10) {
                            RoundButton(icon: "arrow.up.left.and.arrow.down.right", label: "Full screen") { player.show(full: true) }
                            RoundButton(icon: "xmark", label: "Stop") { player.stop() }
                        }
                        .padding(10)
                    }
                }
            HStack {
                Text(player.now?.title ?? "").font(.headline).lineLimit(1)
                Spacer()
                if player.state?.phase == "playing" {
                    Text("Live").font(.caption.bold()).padding(.horizontal, 8).padding(.vertical, 3).background(.red, in: Capsule())
                }
            }
            .padding(.horizontal, 16).padding(.vertical, 12)
            Divider()
        }
        .task(id: "\(controls) \(player.state?.phase ?? "")") {
            guard controls, player.state?.phase == "playing" else { return }
            try? await Task.sleep(nanoseconds: 4_000_000_000)
            if !Task.isCancelled { withAnimation { controls = false } }
        }
    }
}

struct FullPlayer: View {
    @EnvironmentObject private var player: Player
    @State private var controls = true
    @State private var choosing = false
    @State private var dragged: Double?

    var body: some View {
        ZStack {
            Color.black.ignoresSafeArea()
            Picture().ignoresSafeArea()
            Color.black.opacity(controls ? 0.35 : 0.001).ignoresSafeArea()
                .onTapGesture { withAnimation { controls.toggle() } }
                .gesture(DragGesture(minimumDistance: 40).onEnded { if $0.translation.height > 90 { leave() } })
            PlayerNote()
            if controls { bars }
        }
        .statusBarHidden(!controls)
        .persistentSystemOverlays(controls ? .automatic : .hidden)
        .task(id: "\(controls) \(player.state?.phase ?? "") \(dragged == nil) \(choosing)") {
            guard controls, !choosing, dragged == nil, player.state?.phase == "playing" else { return }
            try? await Task.sleep(nanoseconds: 4_000_000_000)
            if !Task.isCancelled { withAnimation { controls = false } }
        }
        .sheet(isPresented: $choosing) { TrackPicker().presentationDetents([.medium, .large]) }
    }

    /// Down to the small player, which keeps playing.
    private func leave() { player.show(full: false) }

    private var bars: some View {
        VStack {
            HStack(spacing: 12) {
                RoundButton(icon: "chevron.down", label: "Make smaller", action: leave)
                VStack(alignment: .leading, spacing: 1) {
                    Text(player.now?.title ?? "").font(.headline).lineLimit(1)
                    if let s = player.now?.subtitle { Text(s).font(.caption).foregroundStyle(.white.opacity(0.75)).lineLimit(1) }
                }
                Spacer()
                if player.state?.capabilities.audioTracks == true || player.state?.capabilities.subtitles == true {
                    RoundButton(icon: "captions.bubble", label: "Audio and subtitles") { choosing = true }
                }
                RoundButton(icon: "xmark", label: "Stop") { player.stop() }
            }
            Spacer()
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
        .transition(.opacity)
    }

    private func clock(_ seconds: Double) -> String {
        let s = Int(max(seconds, 0))
        return s >= 3600 ? String(format: "%d:%02d:%02d", s / 3600, s / 60 % 60, s % 60) : String(format: "%d:%02d", s / 60, s % 60)
    }
}

private struct TrackPicker: View {
    @EnvironmentObject private var player: Player
    @Environment(\.dismiss) private var dismiss

    var body: some View {
        let tracks = player.state?.tracks ?? []
        let audio = tracks.filter { $0.kind == "audio" }
        let subtitles = tracks.filter { $0.kind == "sub" }
        NavigationStack {
            List {
                if !audio.isEmpty {
                    Section("Audio") { ForEach(audio) { t in choice(t.label, t.selected) { player.select(t, kind: "audio") } } }
                }
                if !subtitles.isEmpty {
                    Section("Subtitles") {
                        choice("Off", !subtitles.contains(where: \.selected)) { player.select(nil, kind: "sub") }
                        ForEach(subtitles) { t in choice(t.label, t.selected) { player.select(t, kind: "sub") } }
                    }
                }
            }
            .navigationTitle("Audio and subtitles")
            .navigationBarTitleDisplayMode(.inline)
            .toolbar { ToolbarItem(placement: .confirmationAction) { Button("Done") { dismiss() } } }
        }
    }

    private func choice(_ name: String, _ on: Bool, _ act: @escaping () -> Void) -> some View {
        Button(action: act) {
            HStack {
                Text(name).foregroundStyle(.white)
                Spacer()
                if on { Image(systemName: "checkmark").foregroundStyle(Color.gold) }
            }
        }
        .accessibilityAddTraits(on ? .isSelected : [])
    }
}

/// What plays, small above the menu, on the pages that do not show it.
private struct MiniPlayer: ViewModifier {
    @EnvironmentObject private var player: Player
    let tab: Tab

    func body(content: Content) -> some View {
        content.safeAreaInset(edge: .bottom) {
            if let now = player.now, !player.expanded, !player.inline, player.tab == tab {
                HStack(spacing: 12) {
                    Picture().frame(width: 80, height: 45).clipShape(RoundedRectangle(cornerRadius: 10, style: .continuous))
                    VStack(alignment: .leading, spacing: 1) {
                        Text(now.title).font(.subheadline.weight(.semibold)).lineLimit(1)
                        if let s = now.subtitle { Text(s).font(.caption).foregroundStyle(.secondary).lineLimit(1) }
                    }
                    Spacer(minLength: 0)
                    Button(player.state?.paused == true ? "Play" : "Pause", systemImage: player.state?.paused == true ? "play.fill" : "pause.fill") { player.togglePause() }
                        .labelStyle(.iconOnly).frame(width: 40, height: 44)
                    Button("Stop", systemImage: "xmark") { player.stop() }.labelStyle(.iconOnly).frame(width: 40, height: 44)
                }
                .foregroundStyle(.white)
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
