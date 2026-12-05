import Darwin
import Foundation
import LocalAuthentication
import Security

/// Holds the encryption key and current ciphertext digest outside the plugin
/// library. Only the bundled CLI inherits the other end of the socket.
enum ApprovalCustody {
  enum Failure: Error { case unavailable, invalid, missingEntitlement }
  private static var query: [String: Any] {
    let context = LAContext()
    context.interactionNotAllowed = true
    return [
      kSecClass as String: kSecClassGenericPassword,
      kSecAttrService as String: "app.ekdys.plugin-approvals",
      kSecAttrAccount as String: "local-library",
      kSecUseDataProtectionKeychain as String: true,
      kSecAttrSynchronizable as String: false,
      kSecUseAuthenticationContext as String: context,
    ]
  }

  static func libraryURL(_ path: String) throws -> URL {
    guard let base = FileManager.default.urls(for: .applicationSupportDirectory, in: .userDomainMask).first,
          let identifier = Bundle.main.bundleIdentifier else { throw Failure.invalid }
    let expected = base.appendingPathComponent(identifier).appendingPathComponent("plugin-library")
    guard URL(fileURLWithPath: path).standardizedFileURL.path == expected.standardizedFileURL.path
    else { throw Failure.invalid }
    return expected
  }

  private static func load() throws -> Data? {
    var result: CFTypeRef?
    let read = query.merging([kSecReturnData as String: true]) { _, new in new }
    let status = SecItemCopyMatching(read as CFDictionary, &result)
    if status == errSecItemNotFound { return nil }
    if status == errSecMissingEntitlement { throw Failure.missingEntitlement }
    guard status == errSecSuccess, let bytes = result as? Data, bytes.count == 96
    else { throw Failure.unavailable }
    return bytes
  }

  private static func prepare(_ library: URL) throws {
    if var saved = try load() {
      saved.resetBytes(in: 0..<saved.count)
      return
    }
    // Missing custody must never take over an existing protected library.
    guard !FileManager.default.fileExists(atPath: library.appendingPathComponent("permissions").path)
    else { throw Failure.unavailable }
    var state = Data(count: 96)
    defer { state.resetBytes(in: 0..<state.count) }
    guard state.withUnsafeMutableBytes({ SecRandomCopyBytes(kSecRandomDefault, 64, $0.baseAddress!) }) == errSecSuccess
    else { throw Failure.unavailable }
    let attrs = query.merging([
      kSecValueData as String: state,
      kSecAttrAccessible as String: kSecAttrAccessibleWhenUnlockedThisDeviceOnly,
    ]) { _, new in new }
    switch SecItemAdd(attrs as CFDictionary, nil) {
    case errSecSuccess, errSecDuplicateItem: return
    case errSecMissingEntitlement: throw Failure.missingEntitlement
    default: throw Failure.unavailable
    }
  }

  static func channel(library path: String) throws -> FileHandle? {
    let library = try libraryURL(path)
    guard AccountSession.protectInput() else { throw Failure.unavailable }
    do {
      try prepare(library)
    } catch Failure.missingEntitlement {
      // An ad-hoc build can offer session consent only on an unprotected library.
      guard !FileManager.default.fileExists(atPath: library.appendingPathComponent("permissions").path)
      else { throw Failure.unavailable }
      return nil
    }
    var pair = [Int32](repeating: -1, count: 2)
    guard socketpair(AF_UNIX, SOCK_STREAM, 0, &pair) == 0 else { throw Failure.unavailable }
    let parent = FileHandle(fileDescriptor: pair[0], closeOnDealloc: true)
    let child = FileHandle(fileDescriptor: pair[1], closeOnDealloc: true)
    guard pair.allSatisfy({ fcntl($0, F_SETFD, FD_CLOEXEC) == 0 }),
          fcntl(pair[0], F_SETNOSIGPIPE, 1) == 0 else { throw Failure.unavailable }
    DispatchQueue.global(qos: .utility).async {
      defer { try? parent.close() }
      try? serve(parent)
    }
    return child
  }

  private static func read(_ handle: FileHandle, _ count: Int) throws -> Data {
    var value = Data()
    while value.count < count {
      guard let bytes = try handle.read(upToCount: count - value.count), !bytes.isEmpty
      else { throw Failure.unavailable }
      value.append(bytes)
    }
    return value
  }

  private static func serve(_ handle: FileHandle) throws {
    var pending: Data?
    var expected: Data?
    while true {
      switch try read(handle, 1).first {
      case 0 where pending == nil:
        guard var bytes = try load() else { throw Failure.unavailable }
        defer { bytes.resetBytes(in: 0..<bytes.count) }
        expected = bytes.suffix(32)
        try handle.write(contentsOf: bytes)
      case 1 where pending == nil:
        let next = try read(handle, 32)
        guard var state = try load() else { throw Failure.unavailable }
        defer { state.resetBytes(in: 0..<state.count) }
        guard let selected = expected, state.suffix(32) == selected else { throw Failure.invalid }
        state.replaceSubrange(64..<96, with: next)
        let status = SecItemUpdate(query as CFDictionary, [kSecValueData as String: state] as CFDictionary)
        guard status == errSecSuccess else { throw Failure.unavailable }
        pending = next
        try handle.write(contentsOf: next)
      case 2:
        guard let selected = pending, try read(handle, 32) == selected else { throw Failure.invalid }
        pending = nil
        expected = nil
      default: throw Failure.invalid
      }
    }
  }
}
