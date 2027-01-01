import Foundation

/// For a call that waits for the computer. It gets a thread of its own, so that it holds up neither
/// the screen nor other tasks of Swift.
func offMain<T: Sendable>(_ work: @escaping @Sendable () throws -> T) async throws -> T {
    try await withCheckedThrowingContinuation { continuation in
        DispatchQueue.global(qos: .userInitiated).async {
            continuation.resume(with: Result(catching: work))
        }
    }
}

extension Error {
    /// A sentence for a person.
    var says: String {
        switch self as? Problem {
        case .Said(let says)?, .GoneOn(let says)?: says
        case nil: localizedDescription
        }
    }
}
