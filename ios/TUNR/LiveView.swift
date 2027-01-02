import SwiftUI

struct LiveView: View {
    @EnvironmentObject private var player: Player
    @EnvironmentObject private var library: Library
    @StateObject private var channels = Pager<Channel>("library_channels")
    @ObservedObject private var menu = SideMenu.shared
    @State private var search = ""
    @State private var guide: [Int: NowNext] = [:]
    /// The guide instead of the list, kept for the next time.
    @AppStorage("liveGuide") private var showsGuide = false
    @State private var day = 0
    @State private var jump = 0
    @StateObject private var scrolled = Scrolled()

    /// The search and the switch above the channels.
    private static var top: CGFloat { SearchPlace.room + 48 }

    private var choice: Choice { menu.choice(.live) }

    private struct Wanted: Equatable {
        let choice: Choice
        let search: String
        let revision: Int
    }

    var body: some View {
        NavigationStack {
            list
                .frame(maxWidth: .infinity, maxHeight: .infinity)
                .overlay(alignment: .top) { PageTop(text: $search, prompt: "Search channels", scrolled: scrolled) { bar } }
                .bareTop(scrolled)
                .menuButton()
                .background(Color.ground)
                .navigationTitle(scrolled.down ? "" : choice.name ?? (choice == .favorites ? "Favourites" : "Live TV"))
                .navigationBarTitleDisplayMode(.inline)
        }
        .miniPlayer(on: .live, search: scrolled.low) { SearchBelow(text: $search, prompt: "Search channels", scrolled: scrolled) }
        .task(id: Wanted(choice: choice, search: search, revision: library.revision)) {
            if !search.isEmpty { try? await Task.sleep(nanoseconds: 250_000_000) }
            guard !Task.isCancelled else { return }
            await channels.start(category: choice.name, search: search, favorites: choice == .favorites, sort: "position")
        }
    }

    private var bar: some View {
        HStack(spacing: 10) {
            Picker("Show", selection: $showsGuide) {
                Text("Channels").tag(false)
                Text("Guide").tag(true)
            }
            .pickerStyle(.segmented)
            .frame(maxWidth: 260)
            Spacer(minLength: 0)
            if showsGuide {
                Menu {
                    Picker("Day", selection: $day) {
                        ForEach(-7 ..< 8, id: \.self) { Text(Self.name(ofDay: $0)).tag($0) }
                    }
                } label: {
                    Label(Self.name(ofDay: day), systemImage: "calendar").lineLimit(1)
                }
                Button("Now") {
                    day = 0
                    jump += 1
                }
            }
        }
        .font(.subheadline.weight(.medium))
        .frame(minHeight: 44)
        .padding(.horizontal, 16).padding(.bottom, 4)
    }

    private static func name(ofDay day: Int) -> String {
        switch day {
        case -1: return "Yesterday"
        case 0: return "Today"
        case 1: return "Tomorrow"
        default:
            let date = Calendar.current.date(byAdding: .day, value: day, to: Date()) ?? Date()
            return date.formatted(.dateTime.weekday(.abbreviated).day().month(.abbreviated))
        }
    }

    @ViewBuilder private var list: some View {
        if channels.items.isEmpty {
            Group {
                if channels.loading { ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity) } else { NothingHere(what: "channels") }
            }
            .padding(.top, Self.top)
            .onAppear { scrolled.top() }
        } else if showsGuide {
            GuideView(channels: channels, day: day, jump: jump, scrolled: scrolled, top: Self.top)
        } else {
            List {
                Color.clear.frame(height: Self.top).background(ScrollProbe(scrolled: scrolled)).bare()
                ForEach(channels.items) { channel in
                    row(channel)
                        .listRowInsets(EdgeInsets(top: 0, leading: 16, bottom: 0, trailing: 16))
                        .listRowBackground(player.now?.isChannel(channel.id) == true ? Color.gold.opacity(0.16) : Color.clear)
                        .swipeActions(edge: .trailing) {
                            Button(channel.favorite ? "Remove" : "Favourite", systemImage: channel.favorite ? "heart.slash" : "heart") { toggle(channel) }
                                .tint(.gold)
                        }
                        .task {
                            if channel.id == channels.items.last?.id { await channels.more() }
                        }
                }
                Color.clear.frame(height: SearchPlace.room).bare()
            }
            .listStyle(.plain)
            .scrollDismissesKeyboard(.immediately)
            .environment(\.defaultMinListRowHeight, 44)
            .scrollContentBackground(.hidden)
            .id(channels.list)
            .task(id: "\(channels.items.count) \(library.guideRevision)") { await readGuide() }
        }
    }

    private func row(_ channel: Channel) -> some View {
        Button {
            player.play(.channel(channel), among: channels.items)
        } label: {
            HStack(spacing: 12) {
                RoundedRectangle(cornerRadius: 8, style: .continuous).fill(Color.primary.opacity(0.07))
                    .frame(width: 44, height: 32)
                    .overlay { Artwork(url: channel.logo, width: 44, fit: true, mark: true).padding(4) }
                VStack(alignment: .leading, spacing: 1) {
                    Text(channel.name).font(.subheadline.weight(.medium)).lineLimit(1)
                    if let now = guide[channel.id]?.now {
                        Text(now.title).font(.caption).foregroundStyle(.secondary).lineLimit(1)
                    } else if let quality = channel.quality {
                        Text(quality).font(.caption).foregroundStyle(.secondary)
                    }
                }
                Spacer(minLength: 0)
                if let now = guide[channel.id]?.now { ProgressView(value: now.passed).tint(.gold).frame(width: 64) }
                if channel.favorite { Image(systemName: "heart.fill").font(.footnote).foregroundStyle(Color.gold).accessibilityLabel("Favourite") }
            }
            .frame(minHeight: 52)
            .contentShape(Rectangle())
        }
        .buttonStyle(.plain)
    }

    private func readGuide() async {
        // What is over, or was not in the guide yet, is asked for again.
        let time = Date().timeIntervalSince1970 * 1000
        let ids = channels.items.map(\.id).filter { (guide[$0]?.now?.endMs ?? 0) <= time }
        for start in stride(from: 0, to: ids.count, by: 150) {
            let some = Array(ids[start ..< min(start + 150, ids.count)])
            guard let found: [NowNext] = try? await Engine.call("guide_now_next", ["channelIds": some]), !Task.isCancelled else { return }
            for n in found { guide[n.channelId] = n }
        }
    }

    private func toggle(_ channel: Channel) {
        Task {
            guard let on: Bool = try? await Engine.call("favorite_toggle", ["target": ["kind": "channel", "id": channel.id]]) else { return }
            if let i = channels.items.firstIndex(where: { $0.id == channel.id }) { channels.items[i].favorite = on }
        }
    }
}

private extension View {
    /// Room in a list, with nothing in it.
    func bare() -> some View {
        listRowInsets(EdgeInsets()).listRowBackground(Color.clear).listRowSeparator(.hidden).accessibilityHidden(true)
    }
}

extension Program {
    /// How much of it is over, 0 to 1.
    var passed: Double {
        let now = Date().timeIntervalSince1970 * 1000
        return endMs > startMs ? min(max((now - startMs) / (endMs - startMs), 0), 1) : 0
    }
}
