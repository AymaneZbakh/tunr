import SwiftUI

struct LiveView: View {
    @EnvironmentObject private var player: Player
    @EnvironmentObject private var library: Library
    @StateObject private var channels = Pager<Channel>("library_channels")
    @State private var choice = Choice.all
    @State private var open = false
    @State private var search = ""
    @State private var guide: [Int: NowNext] = [:]

    private struct Wanted: Equatable {
        let choice: Choice
        let search: String
        let revision: Int
    }

    var body: some View {
        NavigationStack {
            Categories(kind: "live", all: "All channels", choice: $choice, open: $open) {
                list.safeAreaInset(edge: .top, spacing: 0) {
                    if player.inline { InlinePlayer().background(Color.ground) }
                }
            }
            .background(Color.ground)
            .navigationTitle(choice.name ?? (choice == .favorites ? "Favourites" : "Live TV"))
            .navigationBarTitleDisplayMode(.inline)
            .toolbar {
                ToolbarItem(placement: .topBarLeading) {
                    Button("Categories", systemImage: "line.3.horizontal") { withAnimation(.snappy) { open.toggle() } }
                }
            }
            .searchable(text: $search, prompt: "Search channels")
            .miniPlayer(on: .live)
        }
        #if DEBUG
        .onReceive(NotificationCenter.default.publisher(for: Trial.openCategories)) { _ in withAnimation(.snappy) { open.toggle() } }
        #endif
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
            .scrollContentBackground(.hidden)
            .task(id: channels.items.count) { await readGuide() }
        }
    }

    private func row(_ channel: Channel) -> some View {
        Button {
            player.play(.channel(channel), among: channels.items)
        } label: {
            HStack(spacing: 14) {
                RoundedRectangle(cornerRadius: 10, style: .continuous).fill(.white.opacity(0.07))
                    .frame(width: 62, height: 46)
                    .overlay { Artwork(url: channel.logo, width: 62, fit: true).padding(6) }
                VStack(alignment: .leading, spacing: 3) {
                    Text(channel.name).font(.body.weight(.medium)).lineLimit(1)
                    if let now = guide[channel.id]?.now {
                        Text(now.title).font(.footnote).foregroundStyle(.secondary).lineLimit(1)
                        ProgressView(value: now.passed).tint(.gold)
                    } else if let quality = channel.quality {
                        Text(quality).font(.footnote).foregroundStyle(.secondary)
                    }
                }
                Spacer(minLength: 0)
                if channel.favorite { Image(systemName: "heart.fill").font(.footnote).foregroundStyle(Color.gold).accessibilityLabel("Favourite") }
            }
            .frame(minHeight: 56)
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
