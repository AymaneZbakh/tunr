import Combine
import UIKit

/// What a command that failed says. The engine has removed any login from it.
struct EngineFailure: LocalizedError, Decodable {
    let kind: String
    let message: String
    var errorDescription: String? { message.replacingOccurrences(of: "invalid input: ", with: "") }
}

/// The way to TUNR's engine: commands by name, and the events it sends.
enum Engine {
    struct Event {
        let name: String
        let json: Data
    }

    static let events = PassthroughSubject<Event, Never>()

    /// Opens the library. Returns why it could not, if so.
    @MainActor static func start() -> String? {
        let failure = tunr_start { name, json in
            let event = Event(name: String(cString: name), json: Data(bytes: json, count: strlen(json)))
            DispatchQueue.main.async { Engine.events.send(event) }
        }
        guard let failure else { return nil }
        defer { tunr_free(failure) }
        return String(cString: failure)
    }

    private final class Pending {
        let continuation: CheckedContinuation<Data, Error>
        init(_ c: CheckedContinuation<Data, Error>) { continuation = c }
    }

    private static func raw(_ command: String, _ args: [String: Any?]) async throws -> Data {
        let body = try JSONSerialization.data(withJSONObject: args.mapValues { $0 ?? NSNull() })
        return try await withCheckedThrowingContinuation { c in
            let context = Unmanaged.passRetained(Pending(c)).toOpaque()
            tunr_call(command, String(decoding: body, as: UTF8.self), context) { context, ok, json in
                let pending = Unmanaged<Pending>.fromOpaque(context).takeRetainedValue()
                let data = Data(bytes: json, count: strlen(json))
                if ok {
                    pending.continuation.resume(returning: data)
                } else {
                    let failure = try? JSONDecoder().decode(EngineFailure.self, from: data)
                    pending.continuation.resume(throwing: failure ?? EngineFailure(kind: "internal", message: "Something went wrong."))
                }
            }
        }
    }

    static func call<T: Decodable>(_ command: String, _ args: [String: Any?] = [:]) async throws -> T {
        try JSONDecoder().decode(T.self, from: await raw(command, args))
    }

    static func run(_ command: String, _ args: [String: Any?] = [:]) async throws {
        _ = try await raw(command, args)
    }

    private final class PendingImage {
        let continuation: CheckedContinuation<Data?, Never>
        init(_ c: CheckedContinuation<Data?, Never>) { continuation = c }
    }

    static func image(_ url: String) async -> Data? {
        await withCheckedContinuation { c in
            let context = Unmanaged.passRetained(PendingImage(c)).toOpaque()
            tunr_image(url, context) { context, bytes, count in
                let pending = Unmanaged<PendingImage>.fromOpaque(context).takeRetainedValue()
                pending.continuation.resume(returning: bytes.map { Data(bytes: $0, count: count) })
            }
        }
    }
}
