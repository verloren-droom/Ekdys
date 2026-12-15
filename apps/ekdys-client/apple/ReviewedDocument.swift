import Foundation
import CryptoKit
import Darwin

/// User-driven editing of a chosen existing document. No URL or file bytes are returned to a plugin.
enum ReviewedDocument {
  static let limit = 1024 * 1024
  enum Failure: Error { case changed, unsupported, unknown }

  struct Snapshot {
    let data: Data
    let revision: String
  }

  static func openSnapshot(_ url: URL) throws -> Snapshot {
    var error: NSError?
    var outcome: Result<Snapshot, Error> = .failure(Failure.unsupported)
    NSFileCoordinator().coordinate(readingItemAt: url, options: .withoutChanges, error: &error) { target in
      outcome = Result { try read(target) }
    }
    if let error { throw error }
    return try outcome.get()
  }

  static func read(_ url: URL) throws -> Snapshot {
    let fd = url.withUnsafeFileSystemRepresentation { path in
      path.map { open($0, O_RDONLY | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC) } ?? -1
    }
    guard fd >= 0 else { throw Failure.unsupported }
    let file = FileHandle(fileDescriptor: fd, closeOnDealloc: true)
    var st = stat()
    guard fstat(fd, &st) == 0, st.st_mode & S_IFMT == S_IFREG, st.st_nlink == 1,
          st.st_size > 0, st.st_size <= limit else { throw Failure.unsupported }
    let data = try file.read(upToCount: Int(st.st_size) + 1) ?? Data()
    guard data.count == st.st_size else { throw Failure.changed }
    let digest = Data(SHA256.hash(data: data)).base64EncodedString()
    return Snapshot(data: data, revision: "\(st.st_dev).\(st.st_ino).\(digest)")
  }

  /// Coordinate with document presenters and atomically replace while keeping the document's metadata.
  static func save(_ url: URL, revision: String, data: Data) throws -> String {
    guard !data.isEmpty, data.count <= limit, String(data: data, encoding: .utf8) != nil else {
      throw Failure.unsupported
    }
    var coordination: NSError?
    var outcome: Result<String, Error>?
    NSFileCoordinator().coordinate(writingItemAt: url, options: .forReplacing, error: &coordination) { target in
      outcome = Result {
        guard try read(target).revision == revision else { throw Failure.changed }
        let writable = target.withUnsafeFileSystemRepresentation { path in
          path.map { open($0, O_WRONLY | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC) } ?? -1
        }
        guard writable >= 0 else { throw Failure.unsupported }
        defer { Darwin.close(writable) }
        let manager = FileManager.default
        let staging = try manager.url(for: .itemReplacementDirectory, in: .userDomainMask,
                                      appropriateFor: target, create: true)
        defer { try? manager.removeItem(at: staging) }
        let candidate = staging.appendingPathComponent("document")
        try data.write(to: candidate, options: .withoutOverwriting)
        guard try read(target).revision == revision else { throw Failure.changed }
        do {
          _ = try manager.replaceItemAt(target, withItemAt: candidate)
          let saved = try read(target)
          guard saved.data == data else { throw Failure.unknown }
          return saved.revision
        } catch { throw Failure.unknown }
      }
    }
    guard let outcome else { throw Failure.unsupported }
    if coordination != nil { throw Failure.unknown }
    return try outcome.get()
  }
}
