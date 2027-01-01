import SwiftUI

/// The theme's light behind glass, which shows what is under it.
struct Backdrop: View {
    var body: some View {
        ZStack {
            Color.ground
            RadialGradient(colors: [Color.gold.opacity(0.34), .clear], center: UnitPoint(x: 0.12, y: 0.06), startRadius: 0, endRadius: 440)
            RadialGradient(colors: [Color.gold.opacity(0.2), .clear], center: UnitPoint(x: 0.95, y: 0.62), startRadius: 0, endRadius: 420)
        }
        .ignoresSafeArea()
        .accessibilityHidden(true)
    }
}

/// A page of settings: glass cards over the theme's light. A long one is a
/// system list, which only makes the rows on the screen.
struct SettingsPage<Content: View>: View {
    let title: String
    let long: Bool
    @ViewBuilder let content: Content

    init(_ title: String, long: Bool = false, @ViewBuilder content: () -> Content) {
        self.title = title
        self.long = long
        self.content = content()
    }

    var body: some View {
        Group {
            if long {
                List { Group { content }.listRowBackground(Color.primary.opacity(0.07)) }.scrollContentBackground(.hidden)
            } else {
                ScrollView {
                    VStack(spacing: 24) { content }
                        .padding(.horizontal, 16).padding(.top, 8).padding(.bottom, 28)
                        .frame(maxWidth: 680).frame(maxWidth: .infinity)
                }
                .scrollDismissesKeyboard(.interactively)
            }
        }
        .background(Backdrop())
        .navigationTitle(title)
        .navigationBarTitleDisplayMode(title == "Settings" ? .large : .inline)
    }
}

/// Rows on one piece of glass, with a title above and a note below.
struct Card<Content: View, Note: View>: View {
    let title: String?
    let content: Content
    let note: Note

    init(_ title: String? = nil, @ViewBuilder content: () -> Content, @ViewBuilder note: () -> Note) {
        self.title = title
        self.content = content()
        self.note = note()
    }

    var body: some View {
        let shape = RoundedRectangle(cornerRadius: 28, style: .continuous)
        VStack(alignment: .leading, spacing: 10) {
            if let title { Text(title).font(.headline).padding(.leading, 18).accessibilityAddTraits(.isHeader) }
            VStack(spacing: 0) { Group { content }.modifier(CardRow()) }
                // The line above the first row.
                .clipped()
                .padding(.vertical, 5)
                .buttonStyle(RowStyle())
                .clipShape(shape)
                .glass(in: shape)
            note.font(.footnote).foregroundStyle(.secondary).padding(.horizontal, 18)
        }
        .frame(maxWidth: .infinity, alignment: .leading)
    }
}

extension Card where Note == EmptyView {
    init(_ title: String? = nil, @ViewBuilder content: () -> Content) { self.init(title, content: content) { EmptyView() } }
}

/// One row, with a line above it. The first one's is outside the card.
private struct CardRow: ViewModifier {
    func body(content: Content) -> some View {
        content
            .padding(.vertical, 4)
            .frame(maxWidth: .infinity, minHeight: 54, alignment: .leading)
            .overlay(alignment: .top) { Rectangle().fill(Color.primary.opacity(0.1)).frame(height: 0.5).offset(y: -0.5) }
            .padding(.horizontal, 18)
    }
}

/// A row that can be tapped anywhere.
struct RowStyle: ButtonStyle {
    @Environment(\.isEnabled) private var enabled

    func makeBody(configuration: Configuration) -> some View {
        configuration.label
            .foregroundStyle(configuration.role == .destructive ? Color.red : Color.gold)
            .frame(maxWidth: .infinity, minHeight: 44, alignment: .leading)
            .contentShape(Rectangle())
            .opacity(!enabled ? 0.4 : configuration.isPressed ? 0.5 : 1)
    }
}

/// A symbol on its own small tile, in the theme's colour.
struct IconTile: View {
    let icon: String

    var body: some View {
        Image(systemName: icon)
            .font(.system(size: 16, weight: .semibold))
            .foregroundStyle(Color.gold)
            .frame(width: 34, height: 34)
            .background(Color.gold.opacity(0.18), in: RoundedRectangle(cornerRadius: 10, style: .continuous))
            .accessibilityHidden(true)
    }
}

/// The way to another page of settings.
struct PaneLink: View {
    let name: String
    var note: String?
    var icon: String?
    var value: String?
    let pane: Pane

    var body: some View {
        NavigationLink(value: pane) {
            HStack(spacing: 14) {
                if let icon { IconTile(icon: icon) }
                VStack(alignment: .leading, spacing: 2) {
                    Text(name).foregroundStyle(Color.primary)
                    if let note { Text(note).font(.footnote).foregroundStyle(Color.secondary).lineLimit(1) }
                }
                Spacer(minLength: 8)
                if let value { Text(value).font(.subheadline).foregroundStyle(Color.secondary) }
                Image(systemName: "chevron.right").font(.footnote.weight(.semibold)).foregroundStyle(Color.secondary)
            }
        }
    }
}

/// A setting with a few values, chosen from a menu.
struct Choices: View {
    let name: String
    let options: [(String, String)]
    let value: String
    let set: (String) -> Void

    init(_ name: String, _ options: [(String, String)], _ value: String, _ set: @escaping (String) -> Void) {
        self.name = name
        self.options = options
        self.value = value
        self.set = set
    }

    var body: some View {
        HStack(spacing: 12) {
            Text(name)
            Spacer(minLength: 0)
            Menu {
                Picker(name, selection: Binding(get: { value }, set: set)) { ForEach(options, id: \.0) { Text($0.1).tag($0.0) } }
            } label: {
                HStack(spacing: 5) {
                    Text(options.first { $0.0 == value }?.1 ?? "").lineLimit(1)
                    Image(systemName: "chevron.up.chevron.down").font(.caption2.weight(.semibold))
                }
                .foregroundStyle(Color.gold)
                .frame(minHeight: 44)
                .contentShape(Rectangle())
            }
            .menuStyle(.button)
            .buttonStyle(.plain)
            .accessibilityLabel(name)
        }
    }
}

struct Fact: View {
    let name: String
    let value: String

    init(_ name: String, _ value: String) {
        self.name = name
        self.value = value
    }

    var body: some View {
        HStack {
            Text(name)
            Spacer(minLength: 12)
            Text(value).foregroundStyle(.secondary).monospacedDigit().multilineTextAlignment(.trailing)
        }
        .accessibilityElement(children: .combine)
    }
}
