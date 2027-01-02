import SwiftUI

/// The programme guide of the channels Live TV lists.
struct GuideView: View {
    fileprivate struct Chosen: Identifiable {
        let channel: Channel
        let program: GuideProgram
        var id: String { "\(channel.id) \(program.id)" }
    }

    @ObservedObject var channels: Pager<Channel>
    /// Days from today.
    let day: Int
    let jump: Int
    let scrolled: Scrolled
    /// Taken by the search and the switch until the guide is scrolled.
    let top: CGFloat
    @EnvironmentObject private var library: Library
    @EnvironmentObject private var player: Player
    @Environment(\.horizontalSizeClass) private var width
    @State private var now = Date()
    @State private var programs: [Int: [GuideProgram]] = [:]
    @State private var asked = Set<Int>()
    @State private var turn = 0
    @State private var rows = (0, 0)
    @State private var chosen: Chosen?
    @State private var unmatched: UnmatchedChannels?

    /// From midnight to six the next morning, so that an evening does not end at
    /// midnight. An hour more or less when the clocks change.
    private var span: ClosedRange<Double> {
        let calendar = Calendar.current
        let from = calendar.date(byAdding: .day, value: day, to: calendar.startOfDay(for: now)) ?? now
        let to = calendar.date(byAdding: .day, value: 1, to: from) ?? from.addingTimeInterval(86_400)
        return from.timeIntervalSince1970 * 1000 ... (to.timeIntervalSince1970 + 21_600) * 1000
    }

    private var nothing: Bool { !programs.isEmpty && programs.values.allSatisfy(\.isEmpty) }
    /// With a guide, other channels may still have programmes: each says it has none.
    private var explains: Bool {
        nothing && (library.guides.values.contains { $0.running || $0.phase == "failed" } || unmatched?.guideChannels == 0
            || (unmatched != nil && programs.count >= channels.items.count))
    }

    var body: some View {
        GeometryReader { place in
            GuideTimeline(channels: channels.items, list: channels.list, programs: programs, day: span, now: now.timeIntervalSince1970 * 1000,
                          playing: player.now?.live == true ? player.now?.id : nil, jump: jump, scrolled: scrolled, top: top, bottom: place.safeAreaInsets.bottom + SearchPlace.room, wide: width == .regular) { c in
                player.play(.channel(c), among: channels.items)
            } onProgram: { c, p in
                chosen = Chosen(channel: c, program: p)
            } onRows: { first, last in
                rows = (first, last)
                read()
                if last >= channels.items.count - 15 { Task { await channels.more() } }
            }
            .ignoresSafeArea(edges: .bottom)
        }
        .overlay { if explains { why } }
        .onAppear { again(forget: false) }
        .onChange(of: day) { _ in again(forget: true) }
        .onChange(of: library.guideRevision) { _ in again(forget: false) }
        .onChange(of: channels.list) { _ in again(forget: true) }
        .onChange(of: channels.items.count) { _ in read() }
        .task {
            while !Task.isCancelled {
                try? await Task.sleep(nanoseconds: 30_000_000_000)
                now = Date()
            }
        }
        .task(id: "\(nothing) \(library.guideRevision)") {
            if nothing { unmatched = try? await Engine.call("guide_unmatched", ["limit": 1]) }
        }
        .sheet(item: $chosen) { c in
            ProgramSheet(channel: c.channel, program: c.program) { channel in player.play(.channel(channel), among: channels.items) }
        }
        #if DEBUG
        .onReceive(NotificationCenter.default.publisher(for: Trial.openProgram)) { note in
            let time = Date().timeIntervalSince1970 * 1000
            if let c = note.object as? Channel, let p = programs[c.id]?.first(where: { $0.startMs <= time && $0.endMs > time }) { chosen = Chosen(channel: c, program: p) } else { chosen = nil }
        }
        #endif
    }

    private func again(forget: Bool) {
        turn += 1
        asked = []
        if forget { programs = [:] }
        read()
    }

    /// The rows in sight and some around them, thirty at a time.
    private func read() {
        let all = channels.items
        guard !all.isEmpty else { return }
        let first = min(max(0, rows.0 - 15) / 30 * 30, all.count - 1), last = min(all.count, (rows.1 + 15) / 30 * 30 + 30)
        guard first < last else { return }
        let ids = all[first ..< last].map(\.id).filter { !asked.contains($0) }
        guard !ids.isEmpty else { return }
        asked.formUnion(ids)
        let mine = turn, window = span
        Task {
            for start in stride(from: 0, to: ids.count, by: 150) {
                let some = Array(ids[start ..< min(start + 150, ids.count)])
                let found: [GuideRow]? = try? await Engine.call("guide_grid", ["channelIds": some, "fromMs": window.lowerBound, "toMs": window.upperBound])
                guard mine == turn else { return }
                if let found { for row in found { programs[row.channelId] = row.programs } } else { asked.subtract(some) }
            }
        }
    }

    /* ---------------------------------------------------- nothing to show */

    private var why: some View {
        let reading = library.guides.values.first { $0.running }
        let failed = library.guides.values.first { $0.phase == "failed" }
        let none = unmatched?.guideChannels == 0
        return VStack(spacing: 12) {
            if let reading {
                ProgressView()
                Text("Reading the TV guide…").font(.headline)
                if reading.programmes > 0 { Text("\(reading.programmes.formatted()) programmes so far").font(.subheadline).foregroundStyle(.secondary) }
            } else if day != 0 {
                Text("No programmes for this day").font(.headline)
            } else {
                Image(systemName: "calendar").font(.system(size: 34)).foregroundStyle(Color.gold)
                Text(failed != nil ? "The TV guide could not be read" : none ? "No TV guide yet" : "These channels are not in your guide").font(.headline)
                Text(failed?.message ?? (none ? "Your source did not send a guide. If your provider gave you a guide link (XMLTV), add it here."
                        : "Some providers name channels differently. You can match them yourself, or add another guide."))
                    .font(.subheadline).foregroundStyle(.secondary).multilineTextAlignment(.center)
                HStack(spacing: 10) {
                    Button(none || failed != nil ? "Add a guide" : "Match channels") {
                        player.settingsPath = none || failed != nil ? [.guide] : [.guide, .unmatched]
                        player.tab = .settings
                    }
                    .mainButton()
                    Button("Try again") { Task { await library.refreshGuides() } }.sideButton()
                }
            }
        }
        .padding(24)
        .frame(maxWidth: 440)
        .glass(in: RoundedRectangle(cornerRadius: 28, style: .continuous))
        .padding(20)
    }
}

/// What a programme is about, and how to watch it.
private struct ProgramSheet: View {
    let channel: Channel
    let program: GuideProgram
    let watch: (Channel) -> Void
    @EnvironmentObject private var player: Player
    @Environment(\.dismiss) private var dismiss
    @State private var detail: ProgramDetail?

    var body: some View {
        let time = Date().timeIntervalSince1970 * 1000
        let on = program.startMs <= time && program.endMs > time
        ScrollView {
            VStack(alignment: .leading, spacing: 14) {
                HStack(spacing: 12) {
                    RoundedRectangle(cornerRadius: 9, style: .continuous).fill(Color.primary.opacity(0.07)).frame(width: 52, height: 38)
                        .overlay { Artwork(url: channel.logo, width: 52, fit: true, mark: true).padding(4) }
                    Text(channel.name).font(.subheadline.weight(.semibold)).foregroundStyle(.secondary).lineLimit(1)
                    Spacer()
                    Button("Close", systemImage: "xmark") { dismiss() }.labelStyle(.iconOnly).foregroundStyle(.secondary).frame(width: 44, height: 44)
                }
                Text(program.title).font(.title2.bold()).accessibilityAddTraits(.isHeader)
                Text(facts).font(.subheadline).foregroundStyle(.secondary)
                if on { ProgressView(value: min(max((time - program.startMs) / max(program.endMs - program.startMs, 1), 0), 1)).tint(.gold) }
                HStack(spacing: 10) {
                    if on {
                        Button { leave { watch(channel) } } label: { Label("Watch now", systemImage: "play.fill") }.mainButton()
                        if program.catchup { Button("From the start", systemImage: "arrow.counterclockwise") { leave(replay) }.sideButton() }
                    } else if program.catchup {
                        Button { leave(replay) } label: { Label("Watch replay", systemImage: "play.fill") }.mainButton()
                    } else {
                        Button { leave { watch(channel) } } label: { Label("Watch channel", systemImage: "tv") }.sideButton()
                    }
                }
                if let about = detail?.description, !about.isEmpty { Text(about).font(.body).foregroundStyle(Color.primary.opacity(0.85)) }
                if let guide = detail?.guide, !guide.isEmpty { Text("From the guide of \(guide)").font(.footnote).foregroundStyle(.secondary) }
            }
            .padding(22)
            .frame(maxWidth: .infinity, alignment: .leading)
        }
        .presentationDetents([.medium, .large])
        .presentationDragIndicator(.visible)
        .task { detail = try? await Engine.call("guide_program", ["channelId": channel.id, "programId": program.id]) }
    }

    private var facts: String {
        let start = Date(timeIntervalSince1970: program.startMs / 1000)
        let date = Calendar.current.isDateInToday(start) ? nil : start.formatted(.dateTime.weekday(.wide).day().month())
        return [date, "\(clockText(program.startMs)) – \(clockText(program.endMs))", program.episode, program.category].compactMap { $0 }.joined(separator: " · ")
    }

    private func leave(_ then: () -> Void) {
        dismiss()
        then()
    }

    private func replay() { player.play(.replay(program, on: channel)) }
}
