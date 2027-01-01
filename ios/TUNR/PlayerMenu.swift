import SwiftUI

/// The player's settings, in glass over the picture: the same as on Windows,
/// and only what the stream has.
struct PlayerMenu: View {
    enum Page { case main, audio, subtitles, look, speed, size, hdr, advanced, details }

    @Binding var page: Page?
    @EnvironmentObject private var player: Player
    @ObservedObject private var status = Player.shared.status

    private typealias Option = (value: String, name: String)
    private static let sizes: [Option] = [("auto", "Original"), ("fill", "Fill the screen"), ("stretch", "Stretch"), ("ratio16x9", "16:9"), ("ratio4x3", "4:3"), ("ratio21x9", "21:9 cinema")]
    private static let tones: [Option] = [("auto", "Automatic"), ("balanced", "Balanced"), ("detailed", "Detailed highlights"), ("clip", "Bright")]
    private static let interlacing: [Option] = [("auto", "Automatic"), ("on", "Always"), ("off", "Off")]
    private static let buffers: [Option] = [("automatic", "Automatic"), ("lowLatency", "Low latency"), ("balanced", "Balanced"), ("stableConnection", "Stable connection")]
    private static let textSizes: [Option] = [("small", "Small"), ("medium", "Medium"), ("large", "Large"), ("extraLarge", "Extra large")]
    private static let colours: [Option] = [("white", "White"), ("yellow", "Yellow"), ("champagne", "Champagne")]
    private static let backgrounds: [Option] = [("outline", "Outline"), ("shadow", "Shadow"), ("box", "Dark box")]

    var body: some View {
        ViewThatFits(in: .vertical) {
            list
            ScrollView { list }
        }
        .frame(width: 320)
        .clipShape(RoundedRectangle(cornerRadius: 28, style: .continuous))
        .glass(in: RoundedRectangle(cornerRadius: 28, style: .continuous))
    }

    private var list: some View {
        VStack(alignment: .leading, spacing: 0) {
            if let s = player.state { content(s) } else { note("Opening…") }
        }
        .padding(.vertical, 8)
    }

    @ViewBuilder private func content(_ s: PlayerState) -> some View {
        let audio = s.tracks.filter { $0.kind == "audio" }
        let subtitles = s.tracks.filter { $0.kind == "sub" }
        let p = s.picture
        let can = s.capabilities
        switch page ?? .main {
        case .main:
            if can.audioTracks { link("Audio", "waveform", .audio, audio.first(where: \.selected)?.label) }
            link("Subtitles", "captions.bubble", .subtitles, subtitles.first(where: \.selected)?.label ?? "Off")
            if can.speed { link("Speed", "speedometer", .speed, speed(s.speed)) }
            if can.video { link("Picture size", "aspectratio", .size, name(player.size, Self.sizes)) }
            if can.toneMapping { link("HDR", "sun.max", .hdr, name(p.toneMapping, Self.tones)) }
            link("Advanced", "slider.horizontal.3", .advanced)
            link("Stream details", "info.circle", .details, s.quality)
        case .audio:
            back("Audio", .main)
            ForEach(audio) { t in choice(t.label, t.selected) { player.select(t, kind: "audio") } }
        case .subtitles:
            back("Subtitles", .main)
            if subtitles.isEmpty {
                note("This stream has no subtitles.")
            } else {
                choice("Off", !subtitles.contains(where: \.selected)) { player.select(nil, kind: "sub") }
                ForEach(subtitles) { t in choice(t.label, t.selected) { player.select(t, kind: "sub") } }
            }
            link("Appearance", "textformat", .look)
        case .look:
            back("Appearance", .subtitles)
            heading("Size")
            choices(Self.textSizes, p.subtitleStyle.size) { v in style(p) { $0.size = v } }
            heading("Colour")
            choices(Self.colours, p.subtitleStyle.color) { v in style(p) { $0.color = v } }
            heading("Background")
            choices(Self.backgrounds, p.subtitleStyle.background) { v in style(p) { $0.background = v } }
            heading("Position")
            choices([("bottom", "Bottom"), ("raised", "Raised")], p.subtitleStyle.raised ? "raised" : "bottom") { v in style(p) { $0.raised = v == "raised" } }
        case .speed:
            back("Speed", .main)
            ForEach([0.5, 0.75, 1, 1.25, 1.5, 2], id: \.self) { v in
                choice(speed(v), abs(s.speed - v) < 0.01) { player.command(["type": "setSpeed", "speed": v]) }
            }
        case .size:
            back("Picture size", .main)
            choices(Self.sizes, player.size) { player.resize($0) }
        case .hdr:
            back("HDR", .main)
            choices(Self.tones, p.toneMapping) { player.command(["type": "setToneMapping", "mode": $0, "dynamicPeak": p.dynamicPeak]) }
            heading("Brightness")
            choices([("scene", "Scene by scene"), ("fixed", "Fixed")], p.dynamicPeak ? "scene" : "fixed") {
                player.command(["type": "setToneMapping", "mode": p.toneMapping, "dynamicPeak": $0 == "scene"])
            }
        case .advanced:
            back("Advanced", .main)
            if can.video {
                heading("Deinterlacing")
                choices(Self.interlacing, p.deinterlace) { player.command(["type": "setDeinterlace", "mode": $0]) }
            }
            heading("Decoding")
            choices([("hardware", "Hardware"), ("software", "Software")], p.hardwareDecoding ? "hardware" : "software") {
                player.command(["type": "setHardwareDecoding", "enabled": $0 == "hardware"])
            }
            heading("Buffering, from the next stream")
            choices(Self.buffers, p.bufferProfile) { player.command(["type": "setBufferProfile", "profile": $0]) }
        case .details:
            back("Stream details", .main)
            fact("Picture", s.videoWidth.flatMap { w in s.videoHeight.map { "\(w) × \($0)" } })
            fact("Frames", s.videoFps.map { "\(Int($0.rounded())) a second" })
            fact("Video", s.videoCodec?.components(separatedBy: " / ").first)
            fact("Audio", s.audioCodec?.uppercased())
            fact("Decoding", s.hwdec == nil ? "Software" : "Hardware")
        }
    }

    private func name(_ value: String, _ options: [Option]) -> String? { options.first { $0.value == value }?.name }
    private func speed(_ v: Double) -> String { v == 1 ? "Normal" : "\(v.formatted())×" }

    private func style(_ p: PictureSettings, _ change: (inout SubtitleStyle) -> Void) {
        var style = p.subtitleStyle
        change(&style)
        player.command(["type": "setSubtitleStyle", "style": style.json])
    }

    private func choices(_ options: [Option], _ value: String, _ set: @escaping (String) -> Void) -> some View {
        ForEach(options, id: \.value) { o in choice(o.name, o.value == value) { set(o.value) } }
    }

    private func link(_ name: String, _ icon: String, _ to: Page, _ value: String? = nil) -> some View {
        line { page = to } label: {
            Image(systemName: icon).foregroundStyle(Color.lamp).frame(width: 26)
            Text(name)
            Spacer(minLength: 8)
            if let value { Text(value).font(.subheadline).foregroundStyle(.secondary).lineLimit(1) }
            Image(systemName: "chevron.right").font(.footnote.weight(.semibold)).foregroundStyle(.secondary)
        }
    }

    private func back(_ name: String, _ to: Page) -> some View {
        line { page = to } label: {
            Image(systemName: "chevron.left").font(.body.weight(.semibold)).foregroundStyle(Color.lamp).frame(width: 26)
            Text(name).fontWeight(.semibold)
            Spacer()
        }
        .accessibilityLabel("Back from \(name)")
    }

    private func choice(_ name: String, _ on: Bool, _ act: @escaping () -> Void) -> some View {
        line(act) {
            Text(name).lineLimit(1)
            Spacer()
            if on { Image(systemName: "checkmark").fontWeight(.semibold).foregroundStyle(Color.lamp) }
        }
        .accessibilityAddTraits(on ? .isSelected : [])
    }

    private func line<L: View>(_ act: @escaping () -> Void, @ViewBuilder label: () -> L) -> some View {
        Button(action: act) {
            HStack(spacing: 10) { label() }.padding(.horizontal, 18).frame(minHeight: 46).contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }

    private func heading(_ text: String) -> some View {
        Text(text).font(.footnote.weight(.semibold)).foregroundStyle(.secondary).padding(.horizontal, 18).padding(.top, 10).padding(.bottom, 2)
    }

    private func note(_ text: String) -> some View {
        Text(text).font(.subheadline).foregroundStyle(.secondary).padding(.horizontal, 18).padding(.vertical, 12)
    }

    @ViewBuilder private func fact(_ name: String, _ value: String?) -> some View {
        if let value {
            HStack {
                Text(name).foregroundStyle(.secondary)
                Spacer()
                Text(value).multilineTextAlignment(.trailing)
            }
            .font(.subheadline).padding(.horizontal, 18).padding(.vertical, 8)
        }
    }
}
