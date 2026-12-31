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

struct DiscoverItem: Decodable {
    let kind: String
    let id: Int
    let title: String
    let year: Int?
    let poster: String?
    let backdrop: String?
    let progress: Double?
    let overview: String?
    var asTitle: Title {
        Title(kind: kind == "series" ? .series : .movie, id: id, title: title, year: year, poster: poster,
              backdrop: backdrop, progress: progress, overview: overview)
    }
}

struct TitleSet: Decodable {
    let title: String
    let items: [DiscoverItem]
    let attribution: String?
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
        let parts = [language, quality].compactMap { $0 }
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

struct Episode: Decodable, Identifiable {
    let episodeId: Int
    let number: Int
    let title: String
    let overview: String?
    let runtimeMin: Int?
    let still: String?
    let progress: Double?
    var id: Int { episodeId }
}

struct Season: Decodable, Identifiable {
    let seasonId: Int
    let number: Int
    let name: String?
    let episodes: [Episode]
    var id: Int { seasonId }
    var label: String { number == 0 ? "Specials" : "Season \(number)" }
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
}

struct Playlist: Decodable, Identifiable {
    let id: String
    let lastSyncAt: Double?
    let syncStatus: String
    let syncError: String?
}

struct Source: Decodable, Identifiable {
    let id: String
    let kind: String
    let name: String
    let playlists: [Playlist]
}

struct ImportSummary: Decodable {
    let channels: Int
    let movies: Int
    let series: Int
}

struct ImportProgress: Decodable {
    let playlistId: String
    let phase: String
    let parsed: Int
    let summary: ImportSummary
    let message: String?
    var running: Bool { !["ready", "failed", "cancelled"].contains(phase) }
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
    let audioTracks: Bool
    let subtitles: Bool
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
    var busy: Bool { ["resolving", "opening", "buffering", "seeking", "recovering"].contains(phase) }
}

struct PlaybackIssue: Decodable {
    let status: String
    let message: String
}

struct Settings: Decodable {
    let hardwareDecoding: Bool
    let onlineMetadata: Bool
    let autoNextEpisode: Bool
    let backgroundRefresh: Bool
}

struct UpNext: Decodable {
    let episodeId: Int
    let title: String
}
