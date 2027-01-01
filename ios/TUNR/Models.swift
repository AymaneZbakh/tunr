import Foundation

// What the engine answers with (src/bindings has every field).

struct Page<Item: Decodable>: Decodable {
    let items: [Item]
    let nextCursor: String?
}

struct Channel: Decodable, Identifiable, Equatable {
    let channelId: Int
    let name: String
    let number: Int?
    let logo: String?
    let category: String?
    let quality: String?
    var favorite: Bool
    var id: Int { channelId }
}

struct Category: Decodable, Identifiable {
    let name: String
    let items: Int
    var id: String { name }
}

/// A film or series in a grid or row.
struct Title: Identifiable, Hashable {
    enum Kind: String { case movie, series }
    let kind: Kind
    let id: Int
    let title: String
    let year: Int?
    let poster: String?
    var backdrop: String?
    var progress: Double?
    var overview: String?
    var rating: String?
    var favorite = false
    /// A film and a series may have the same number.
    var key: String { "\(kind.rawValue)\(id)" }
}

struct Movie: Decodable {
    let movieId: Int
    let title: String
    let year: Int?
    let poster: String?
    let progress: Double?
    var asTitle: Title { Title(kind: .movie, id: movieId, title: title, year: year, poster: poster, progress: progress) }
}

struct Series: Decodable {
    let seriesId: Int
    let title: String
    let year: Int?
    let poster: String?
    var asTitle: Title { Title(kind: .series, id: seriesId, title: title, year: year, poster: poster) }
}

struct Rating: Decodable {
    let value: Double
    let scale: Double
    var text: String { String(format: "%.1f", value) + (scale == 10 ? "" : "/\(Int(scale))") }
}

struct DiscoverItem: Decodable {
    struct Play: Decodable {
        let kind: String
        let id: Int
    }

    let kind: String
    let id: Int
    let title: String
    let year: Int?
    let poster: String?
    let backdrop: String?
    let progress: Double?
    let overview: String?
    let rating: Rating?
    let subtitle: String?
    let favorite: Bool
    /// What to go on with, when it was begun.
    let play: Play?
    let genres: [String]
    let runtimeMin: Int?
    let cast: [String]
    var key: String { "\(kind)\(id)" }
    var asTitle: Title {
        Title(kind: kind == "series" ? .series : .movie, id: id, title: title, year: year, poster: poster,
              backdrop: backdrop, progress: progress, overview: overview, rating: rating?.text, favorite: favorite)
    }
}

struct TitleSet: Decodable, Identifiable, Hashable {
    let id: String
    let title: String
    let subtitle: String
    let layout: String
    let items: [DiscoverItem]
    let attribution: String?
    /// The title a "Because you watched …" row is based on.
    var seed: String { title.hasPrefix("Because you watched ") ? String(title.dropFirst(20)) : title }

    static func == (a: TitleSet, b: TitleSet) -> Bool { a.id == b.id }
    func hash(into hasher: inout Hasher) { hasher.combine(id) }
}

struct HomeContent: Decodable {
    let featured: [DiscoverItem]
    let continueMovies: [DiscoverItem]
    let continueSeries: [DiscoverItem]
    let recommended: TitleSet?
    let top: TitleSet?
    let recentMovies: [DiscoverItem]
    let recentSeries: [DiscoverItem]
}

struct Program: Decodable {
    let startMs: Double
    let endMs: Double
    let title: String
}

/// A programme as the guide shows it.
struct GuideProgram: Decodable, Identifiable {
    let id: Int
    let startMs: Double
    let endMs: Double
    let title: String
    let category: String?
    let episode: String?
    /// The source still has it, to watch again.
    let catchup: Bool
}

struct GuideRow: Decodable {
    let channelId: Int
    let programs: [GuideProgram]
}

struct ProgramDetail: Decodable {
    let description: String?
    let guide: String
}

/// How reading a source's own guide goes.
struct GuideProgress: Decodable {
    let playlistId: String
    let phase: String
    let programmes: Int
    let message: String?
    var running: Bool { ["queued", "downloading"].contains(phase) }
}

struct NowNext: Decodable {
    let channelId: Int
    let now: Program?
    let next: Program?
}

struct Version: Decodable, Identifiable {
    let id: Int
    let source: String
    let name: String
    let quality: String?
    let language: String?
    var label: String {
        let parts = [language.map(languageName), quality].compactMap { $0 }
        return parts.isEmpty ? name : parts.joined(separator: " · ")
    }
}

struct Metadata: Decodable {
    let overview: String?
    let posterLarge: String?
}

struct Resume: Decodable {
    let positionMs: Double
    let durationMs: Double?
}

struct MoviePage: Decodable {
    let title: String
    let year: Int?
    let overview: String?
    let poster: String?
    let backdrop: String?
    let runtimeMin: Int?
    let genres: [String]
    let cast: [String]
    let versions: [Version]
    let resume: Resume?
    let favorite: Bool
    let metadata: Metadata
}

/// One source's copy of an episode.
struct EpisodeVersion: Decodable {
    let variantId: Int
    let language: String?
    /// What this copy calls the episode.
    let title: String?
}

struct Episode: Decodable, Identifiable {
    let episodeId: Int
    let number: Int
    let title: String
    let overview: String?
    let runtimeMin: Int?
    let still: String?
    let progress: Double?
    let versions: [EpisodeVersion]
    var id: Int { episodeId }

    func version(in language: String?) -> EpisodeVersion? { language.flatMap { l in versions.first { $0.language == l } } }
}

struct Season: Decodable, Identifiable {
    let seasonId: Int
    let number: Int
    let name: String?
    let episodes: [Episode]
    var id: Int { seasonId }
    var label: String { number == 0 ? "Specials" : "Season \(number)" }
}

/// "es" → "Spanish", and what sources write that is no language's code.
func languageName(_ code: String) -> String {
    let special = ["multi": "Multi-language", "vostfr": "French subtitles", "vost": "Subtitled", "sub": "Subtitled", "vo": "Original version"]
    if let name = special[code.lowercased()] { return name }
    let name = Locale(identifier: "en").localizedString(forLanguageCode: code)
    return name.flatMap { $0.lowercased() == code.lowercased() ? nil : $0 } ?? code.uppercased()
}

struct SeriesPage: Decodable {
    let title: String
    let year: Int?
    let overview: String?
    let poster: String?
    let backdrop: String?
    let genres: [String]
    let cast: [String]
    let favorite: Bool
    let seasons: [Season]
    let metadata: Metadata

    /// The languages its episodes come in, the most offered first.
    var languages: [String] {
        var counts: [String: Int] = [:]
        for e in seasons.flatMap(\.episodes) { for l in Set(e.versions.compactMap(\.language)) { counts[l, default: 0] += 1 } }
        return counts.sorted { $0.value != $1.value ? $0.value > $1.value : $0.key < $1.key }.map(\.key)
    }
}

struct Playlist: Decodable, Identifiable {
    let id: String
    let lastSyncAt: Double?
    let syncStatus: String
    let syncError: String?
    let name: String
    let epgStatus: String
    let epgError: String?
    let epgOffsetMin: Int
}

/// JSON kept as it came, to be sent back whole.
struct JSON: Decodable {
    let any: Any

    init(from decoder: Decoder) throws {
        let c = try decoder.singleValueContainer()
        if c.decodeNil() { any = NSNull() }
        else if let v = try? c.decode(Bool.self) { any = v }
        else if let v = try? c.decode(Int.self) { any = v }
        else if let v = try? c.decode(Double.self) { any = v }
        else if let v = try? c.decode(String.self) { any = v }
        else if let v = try? c.decode([JSON].self) { any = v.map(\.any) }
        else { any = try c.decode([String: JSON].self).mapValues(\.any) }
    }
}

struct Source: Decodable, Identifiable {
    let id: String
    let kind: String
    let name: String
    let enabled: Bool
    let playlists: [Playlist]
    let config: [String: Any]

    private enum Keys: String, CodingKey { case id, kind, name, enabled, playlists, config }

    init(from decoder: Decoder) throws {
        let c = try decoder.container(keyedBy: Keys.self)
        id = try c.decode(String.self, forKey: .id)
        kind = try c.decode(String.self, forKey: .kind)
        name = try c.decode(String.self, forKey: .name)
        enabled = try c.decode(Bool.self, forKey: .enabled)
        playlists = try c.decode([Playlist].self, forKey: .playlists)
        config = try c.decode(JSON.self, forKey: .config).any as? [String: Any] ?? [:]
    }

    /// Where it comes from, without any login: a link may hold one.
    var place: String {
        if let server = config["server"] as? String {
            let host = URLComponents(string: server.contains("://") ? server : "http://\(server)")?.host ?? "server"
            return kind == "stalker" ? "Portal \(host)" : host
        }
        return config["path"] is String ? "Playlist file" : "Playlist link"
    }
}

struct ImportSummary: Decodable {
    let channels: Int
    let movies: Int
    let series: Int
}

struct ImportSection: Decodable {
    let name: String
    let state: String
}

struct ImportProgress: Decodable {
    let playlistId: String
    let phase: String
    let parsed: Int
    let summary: ImportSummary
    let message: String?
    let bytes: Double
    let totalBytes: Double?
    let bytesPerSec: Double
    let elapsedMs: Double
    let sections: [ImportSection]
    var running: Bool { !["ready", "failed", "cancelled"].contains(phase) }

    /// How far, 0 to 1 (as src/features/sources/importProgress.ts); nil when it cannot be told.
    var fraction: Double? {
        switch phase {
        case "ready": return 1
        case "queued", "connecting", "authenticating": return 0.02
        case "finalizing": return 0.97
        default: break
        }
        let download = totalBytes.flatMap { $0 > 0 ? min(1, bytes / $0) : nil }
        var done = download
        if !sections.isEmpty {
            let over = Double(sections.filter { ["ready", "unchanged", "failed"].contains($0.state) }.count)
            let part = sections.contains { $0.state == "loading" } ? download ?? 0.5 : 0
            done = (over + part) / Double(sections.count)
        }
        return done.map { min(0.97, max(0.02, $0)) }
    }
}

struct Track: Decodable, Identifiable {
    let id: Int
    let kind: String
    let title: String?
    let lang: String?
    let selected: Bool
    var label: String {
        let language = lang.flatMap { Locale.current.localizedString(forLanguageCode: $0) } ?? lang
        let parts = [language?.capitalized, title].compactMap { $0 }.filter { !$0.isEmpty }
        return parts.isEmpty ? "Track \(id)" : parts.joined(separator: " · ")
    }
}

struct Capabilities: Decodable {
    let seek: Bool
    let speed: Bool
    let audioTracks: Bool
    let subtitles: Bool
    let video: Bool
    let toneMapping: Bool
}

struct PictureSettings: Decodable {
    let deinterlace: String
    let toneMapping: String
    let dynamicPeak: Bool
    let bufferProfile: String
    let subtitleStyle: SubtitleStyle
    let hardwareDecoding: Bool
}

struct PlayerState: Decodable {
    let phase: String
    let paused: Bool
    let live: Bool
    let position: Double?
    let duration: Double?
    let lastError: String?
    let videoWidth: Int?
    let videoHeight: Int?
    let hwdec: String?
    let tracks: [Track]
    let capabilities: Capabilities
    let picture: PictureSettings
    let speed: Double
    let videoFps: Double?
    let videoCodec: String?
    let audioCodec: String?
    /// "FHD · 50 FPS": what the stream really is.
    var quality: String? {
        guard let w = videoWidth, let h = videoHeight else { return nil }
        let size = w >= 3200 || h >= 1800 ? "4K" : w >= 1800 || h >= 1000 ? "FHD" : w >= 1200 || h >= 700 ? "HD" : "SD"
        return videoFps.map { "\(size) · \(Int($0.rounded())) FPS" } ?? size
    }
    var busy: Bool { ["resolving", "opening", "buffering", "seeking", "recovering"].contains(phase) }
}

struct PlaybackIssue: Decodable {
    let status: String
    let message: String
}

struct SubtitleStyle: Codable, Equatable {
    var size: String
    var color: String
    var background: String
    var raised: Bool
    var json: [String: Any] { ["size": size, "color": color, "background": background, "raised": raised] }
}

struct Settings: Decodable {
    let theme: String
    let motion: String
    let hardwareDecoding: Bool
    let onlineMetadata: Bool
    let autoNextEpisode: Bool
    let backgroundRefresh: Bool
    let refreshHours: Int
    let bufferProfile: String
    let deinterlace: String
    let toneMapping: String
    let dynamicPeak: Bool
    let subtitleStyle: SubtitleStyle
    let subtitlesAlways: Bool
    let subtitleLanguage: String?
    let preferredLanguage: String?
    let preferredQuality: String
}

struct StorageInfo: Decodable {
    let databaseBytes, reclaimableBytes, imageBytes: Double
    let cacheEntries, channels, movies, series, episodes, programs, historyEntries, resumePoints: Int
}

struct Backup: Decodable, Identifiable {
    let name: String
    let bytes: Double
    let createdAt: Double
    let beforeRestore: Bool
    var id: String { name }
}

struct ParentalStatus: Decodable {
    let pinSet: Bool
    let engaged: Bool
}

struct LockableCategory: Decodable, Identifiable {
    let playlistId: String
    let source: String
    let kind: String
    let sourceId: String
    let name: String
    let locked: Bool
    var id: String { "\(playlistId)|\(kind)|\(sourceId)" }
}

struct PlaylistGroup: Decodable, Identifiable {
    let playlistId: String
    let source: String
    let name: String
    let kinds: [String]
    let chosen: String?
    var id: String { "\(playlistId)|\(name)" }
}

struct GuideSource: Decodable, Identifiable {
    let id: Int
    let name: String
    let url: String
    let enabled: Bool
    let offsetMin: Int
    let status: String
    let error: String?
    let programmes: Int?
    let channels: Int?
}

struct GuideChannel: Decodable, Identifiable {
    let epgChannel: String
    let displayName: String?
    let guide: String
    var id: String { "\(guide)|\(epgChannel)" }
}

struct UnmatchedChannel: Decodable, Identifiable {
    let channelId: Int
    let name: String
    let suggestion: GuideChannel?
    var id: Int { channelId }
}

struct UnmatchedChannels: Decodable {
    let total: Int
    let guideChannels: Int
    let items: [UnmatchedChannel]
}

struct MetadataSource: Decodable, Identifiable {
    let id: String
    let name: String
    let license: String
    let attribution: String?
    let homepage: String?
    let unavailable: String?
}

struct Diagnostics: Decodable {
    struct Playback: Decodable {
        let available: Bool
        let clientApi: String?
        let error: String?
    }
    let appVersion: String
    let schemaVersion: Int
    let sqliteVersion: String
    let playback: Playback
}

struct UpNext: Decodable {
    let episodeId: Int
    let seriesId: Int
    let title: String
}
