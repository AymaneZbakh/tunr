import SwiftUI

struct LiveView: View {
    @EnvironmentObject private var player: Player
    @EnvironmentObject private var library: Library
    @StateObject private var channels = Pager<Channel>("library_channels")
    @ObservedObject private var menu = SideMenu.shared
    @State private var search = ""
    @State private var guide: [Int: NowNext] = [:]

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
            .menuButton()
            .background(Color.ground)
            .navigationTitle(choice.name ?? (choice == .favorites ? "Favourites" : "Live TV"))
            .navigationBarTitleDisplayMode(.inline)
            .searchable(text: $search, prompt: "Search channels")
        }
        .miniPlayer(on: .live)
        .task(id: Wanted(choice: choice, search: search, revision: library.revision)) {
            if !search.isEmpty { try? await Task.sleep(nanoseconds: 250_000_000) }
            guard !Task.isCancelled else { return }
            await channels.start(category: choice.name, search: search, favorites: choice == .favorites, sort: "position")
        }
    }

    @ViewBuilder private var list: some View {
        if channels.items.isEmpty {
            if channels.loading { ProgressView().frame(maxWidth: .infinity, maxHeight: .infinity) } else { NothingHere(what: "channels") }
        } else {
            List(channels.items) { channel in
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
            .listStyle(.plain)
            .environment(\.defaultMinListRowHeight, 44)
            .scrollContentBackground(.hidden)
            .id(channels.list)
            .task(id: channels.items.count) { await readGuide() }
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
        let ids = channels.items.map(\.id).filter { guide[$0] == nil }
        guard !ids.isEmpty, let found: [NowNext] = try? await Engine.call("guide_now_next", ["channelIds": ids]) else { return }
        for n in found { guide[n.channelId] = n }
    }

    private func toggle(_ channel: Channel) {
        Task {
            guard let on: Bool = try? await Engine.call("favorite_toggle", ["target": ["kind": "channel", "id": channel.id]]) else { return }
            if let i = channels.items.firstIndex(where: { $0.id == channel.id }) { channels.items[i].favorite = on }
        }
    }
}

extension Program {
    /// How much of it is over, 0 to 1.
    var passed: Double {
        let now = Date().timeIntervalSince1970 * 1000
        return endMs > startMs ? min(max((now - startMs) / (endMs - startMs), 0), 1) : 0
    }
}
