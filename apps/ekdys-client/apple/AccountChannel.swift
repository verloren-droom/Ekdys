import CryptoKit
import Darwin
import Foundation
import Security

enum AccountSessionError: Error {
  case invalid, transport, expired
}

// Owns the local endpoint and frame key. One caller serializes exchanges.
// Shutdown may interrupt an exchange without transferring or closing its descriptor.
final class AccountChannel {
  static let requestTimeout: UInt64 = 15_000_000_000

  private let handle: FileHandle
  private let profile: Data
  private let key: SymmetricKey
  private let nonce = try! ChaChaPoly.Nonce(data: Data(repeating: 0, count: 12))
  var deadline: UInt64

  static func socketPair() throws -> (FileHandle, Int32) {
    var pair: [Int32] = [-1, -1]
    guard socketpair(AF_UNIX, SOCK_STREAM, 0, &pair) == 0 else {
      throw AccountSessionError.transport
    }
    guard pair.allSatisfy({ fcntl($0, F_SETFD, FD_CLOEXEC) == 0 }),
          fcntl(pair[0], F_SETNOSIGPIPE, 1) == 0,
          fcntl(pair[0], F_SETFL, O_NONBLOCK) == 0 else {
      for descriptor in pair { _ = Darwin.close(descriptor) }
      throw AccountSessionError.transport
    }
    return (FileHandle(fileDescriptor: pair[0], closeOnDealloc: true), pair[1])
  }

  init(handle: FileHandle, profile: Data, root: Data) {
    self.handle = handle
    self.profile = profile
    key = SymmetricKey(data: root)
    deadline = DispatchTime.now().uptimeNanoseconds + Self.requestTimeout
  }

  func initialize(_ root: Data) throws { try write(root) }
  func cancel() { _ = shutdown(handle.fileDescriptor, SHUT_RDWR) }

  static func protectInput() -> Bool {
    var limit = rlimit(rlim_cur: 0, rlim_max: 0)
    return setrlimit(RLIMIT_CORE, &limit) == 0 &&
      getrlimit(RLIMIT_CORE, &limit) == 0 && limit.rlim_cur == 0 && limit.rlim_max == 0
  }

  static func hex(_ string: String, length: Int? = nil, max: Int = 32768) -> Data? {
    let count = string.utf8.count
    guard count > 0, count.isMultiple(of: 2), count <= 2 * max,
          length.map({ count == 2 * $0 }) ?? true else { return nil }
    var bytes = Data(string.utf8)
    defer { bytes.resetBytes(in: 0..<bytes.count) }
    func nibble(_ byte: UInt8) -> UInt8? {
      switch byte {
      case 48...57: return byte - 48
      case 97...102: return byte - 87
      default: return nil
      }
    }
    var result = Data(capacity: bytes.count / 2)
    for i in stride(from: 0, to: bytes.count, by: 2) {
      guard let high = nibble(bytes[i]), let low = nibble(bytes[i + 1]) else {
        result.resetBytes(in: 0..<result.count)
        return nil
      }
      result.append(high << 4 | low)
    }
    return result
  }

  func sendJSON(_ value: [String: Any]) throws {
    var plain = try JSONSerialization.data(withJSONObject: value, options: [.withoutEscapingSlashes])
    defer { plain.resetBytes(in: 0..<plain.count) }
    try send(plain)
  }

  func send(_ plain: Data) throws {
    guard !plain.isEmpty, plain.count <= 131072 else { throw AccountSessionError.invalid }
    let salt = try Self.randomBytes()
    let box = try ChaChaPoly.seal(plain, using: derived(salt, tag: 0), nonce: nonce,
                                  authenticating: context(0) + salt)
    let body = salt + box.ciphertext + box.tag
    var length = UInt32(body.count).bigEndian
    try withUnsafeBytes(of: &length) { try write(Data($0)) }
    try write(body)
  }

  func reply(tag: UInt8 = 2, maxPlainBytes: Int = 4096) throws -> [String: Any] {
    let frame = try replyFrame(expected: tag, maxPlainBytes: maxPlainBytes)
    return frame.value
  }

  func replyFrame(expected: UInt8? = nil, maxPlainBytes: Int = 4096) throws -> (tag: UInt8, value: [String: Any]) {
    let header = try read(5)
    guard let tag = header.first, tag == 1 || tag == 2, expected.map({ $0 == tag }) ?? true
    else { throw AccountSessionError.invalid }
    var decoded = try openEnvelope(header, tag: tag, sizes: 49...(maxPlainBytes + 48))
    defer { decoded.resetBytes(in: 0..<decoded.count) }
    guard let value = try JSONSerialization.jsonObject(with: decoded) as? [String: Any] else {
      throw AccountSessionError.invalid
    }
    return (tag, value)
  }

  func readEnvelope(tag: UInt8, sizes: ClosedRange<Int>) throws -> Data {
    try openEnvelope(read(5), tag: tag, sizes: sizes)
  }

  private func openEnvelope(_ header: Data, tag: UInt8, sizes: ClosedRange<Int>) throws -> Data {
    let size = header.dropFirst().reduce(0) { ($0 << 8) | Int($1) }
    guard header.first == tag, sizes.contains(size) else { throw AccountSessionError.invalid }
    let response = try read(size)
    let replySalt = response.prefix(32)
    let sealed = try ChaChaPoly.SealedBox(nonce: nonce,
      ciphertext: response.dropFirst(32).dropLast(16), tag: response.suffix(16))
    return try ChaChaPoly.open(sealed, using: derived(replySalt, tag: tag),
                               authenticating: context(tag) + replySalt)
  }

  private static func randomBytes() throws -> Data {
    var salt = Data(count: 32)
    let status = salt.withUnsafeMutableBytes {
      SecRandomCopyBytes(kSecRandomDefault, $0.count, $0.baseAddress!)
    }
    guard status == errSecSuccess else { throw AccountSessionError.transport }
    return salt
  }

  private func context(_ tag: UInt8) -> Data {
    Data("Ekdys server local configuration\0\u{1}".utf8) + Data([tag]) + profile
  }

  private func derived(_ salt: Data, tag: UInt8) -> SymmetricKey {
    HKDF<SHA256>.deriveKey(inputKeyMaterial: key, salt: salt, info: context(tag), outputByteCount: 32)
  }

  private func wait(_ events: Int16) throws {
    while true {
      let now = DispatchTime.now().uptimeNanoseconds
      guard now < deadline else { throw AccountSessionError.expired }
      var descriptor = pollfd(fd: handle.fileDescriptor, events: events, revents: 0)
      let wait = poll(&descriptor, 1, Int32((deadline - now + 999_999) / 1_000_000))
      if wait > 0 { return }
      if wait < 0 && errno != EINTR { throw AccountSessionError.transport }
    }
  }

  private func write(_ bytes: Data) throws {
    try bytes.withUnsafeBytes { buffer in
      var offset = 0
      while offset < buffer.count {
        try wait(Int16(POLLOUT))
        let count = Darwin.write(handle.fileDescriptor, buffer.baseAddress!.advanced(by: offset),
                                 buffer.count - offset)
        if count > 0 { offset += count }
        else if count == 0 || (errno != EINTR && errno != EAGAIN) {
          throw AccountSessionError.transport
        }
      }
    }
  }

  private func read(_ size: Int) throws -> Data {
    var bytes = Data(count: size)
    try bytes.withUnsafeMutableBytes { buffer in
      var offset = 0
      while offset < size {
        try wait(Int16(POLLIN))
        let count = Darwin.read(handle.fileDescriptor, buffer.baseAddress!.advanced(by: offset),
                                size - offset)
        if count > 0 { offset += count }
        else if count == 0 || (errno != EINTR && errno != EAGAIN) {
          throw AccountSessionError.transport
        }
      }
    }
    return bytes
  }
}
