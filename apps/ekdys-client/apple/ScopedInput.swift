import Darwin
import Foundation

/// Keeps a picked file or directory and its system grant under one owner.
final class ScopedInput {
  private let url: URL
  private let scoped: Bool
  let file: FileHandle
  let directory: Bool
  let size: Int64

  convenience init?(_ url: URL) {
    var denied = false
    self.init(url, directory: false, denied: &denied)
  }

  init?(_ url: URL, directory: Bool, denied: inout Bool) {
    let scoped = url.startAccessingSecurityScopedResource()
    let flags = O_RDONLY | O_NOFOLLOW | O_NONBLOCK | O_CLOEXEC | (directory ? O_DIRECTORY : 0)
    let fd = url.withUnsafeFileSystemRepresentation { path in path.map { open($0, flags) } ?? -1 }
    var info = stat()
    guard fd >= 0, fstat(fd, &info) == 0,
          info.st_mode & S_IFMT == (directory ? S_IFDIR : S_IFREG) else {
      denied = fd < 0 && (errno == EACCES || errno == EPERM)
      if fd >= 0 { Darwin.close(fd) }
      if scoped { url.stopAccessingSecurityScopedResource() }
      return nil
    }
    self.url = url
    self.scoped = scoped
    self.directory = directory
    file = FileHandle(fileDescriptor: fd, closeOnDealloc: true)
    size = info.st_size
  }

  deinit {
    try? file.close()
    if scoped { url.stopAccessingSecurityScopedResource() }
  }

  /// A short read need not mean EOF. Never deliver a partial selection.
  static func read(_ fd: Int32, offset: Int64, count: Int) -> Data? {
    var data = Data(count: count)
    let complete = data.withUnsafeMutableBytes { buffer in
      guard let base = buffer.baseAddress else { return false }
      var filled = 0
      while filled < count {
        let n = pread(fd, base.advanced(by: filled), count - filled, offset + Int64(filled))
        if n < 0 && errno == EINTR { continue }
        guard n > 0 else { return false }
        filled += n
      }
      return true
    }
    return complete ? data : nil
  }

  static func contents(_ fd: Int32, limit: Int) -> Data? {
    var info = stat()
    guard fstat(fd, &info) == 0, info.st_mode & S_IFMT == S_IFREG,
          info.st_size > 0, info.st_size <= limit,
          let data = read(fd, offset: 0, count: Int(info.st_size)),
          fstat(fd, &info) == 0, info.st_size == data.count else { return nil }
    return data
  }

  func contents(limit: Int) -> Data? {
    Self.contents(file.fileDescriptor, limit: limit)
  }
}
