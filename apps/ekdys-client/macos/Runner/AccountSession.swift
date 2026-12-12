import CryptoKit
import Darwin
import Foundation
import Security

enum AccountSessionError: Error {
  case invalid, transport, expired
}

// One authenticated local connection to the bundled CLI's existing login command.
// File handles and the child remain owned by this session until it is reaped.
final class AccountSession {
  private static let requestTimeout: UInt64 = 15_000_000_000
  private static let avatarFrameBytes = 2 + 64 * 64 * 4
  static let avatarSizes = avatarFrameBytes...(avatarFrameBytes * 7)

  static func acceptsAvatar(_ size: Int) -> Bool {
    avatarSizes.contains(size) && size.isMultiple(of: avatarFrameBytes)
  }

  private let handle: FileHandle
  private let process: Process
  private let profile: Data
  private let key: SymmetricKey
  private var deadline: UInt64
  private let nonce = try! ChaChaPoly.Nonce(data: Data(repeating: 0, count: 12))

  static func protectInput() -> Bool {
    var limit = rlimit(rlim_cur: 0, rlim_max: 0)
    return setrlimit(RLIMIT_CORE, &limit) == 0 &&
      getrlimit(RLIMIT_CORE, &limit) == 0 && limit.rlim_cur == 0 && limit.rlim_max == 0
  }

  enum Operation: String {
    case account = "connect-public-account"
    case management = "manage-public"
    case registration = "register-public"
  }

  enum RegistrationCodePrompt {
    case sent, deliveryUnknown, retry
  }

  init(cli: URL, publicBinding: String, operation: Operation = .account, approvalChannel: FileHandle? = nil) throws {
    var root = SymmetricKey(size: .bits256).withUnsafeBytes { Data($0) }
    defer { root.resetBytes(in: 0..<root.count) }
    guard let binding = Self.hex(publicBinding, length: 32) else {
      throw AccountSessionError.invalid
    }
    self.profile = binding
    key = SymmetricKey(data: root)
    var pair: [Int32] = [-1, -1]
    guard socketpair(AF_UNIX, SOCK_STREAM, 0, &pair) == 0 else {
      throw AccountSessionError.transport
    }
    let parent = FileHandle(fileDescriptor: pair[0], closeOnDealloc: true)
    let child = FileHandle(fileDescriptor: pair[1], closeOnDealloc: true)
    defer { try? child.close() }
    guard pair.allSatisfy({ fcntl($0, F_SETFD, FD_CLOEXEC) == 0 }),
          fcntl(pair[0], F_SETNOSIGPIPE, 1) == 0,
          fcntl(pair[0], F_SETFL, O_NONBLOCK) == 0 else {
      throw AccountSessionError.transport
    }
    handle = parent
    process = Process()
    process.executableURL = cli
    process.arguments = ["server", operation.rawValue, publicBinding] + (approvalChannel == nil ? [] : ["--protected-approvals"])
    process.environment = ["LANG": "en_US.UTF-8"]
    process.standardInput = child
    process.standardOutput = FileHandle.nullDevice
    process.standardError = approvalChannel ?? FileHandle.nullDevice
    deadline = DispatchTime.now().uptimeNanoseconds + Self.requestTimeout
    try process.run()
    do {
      try write(root)
    } catch {
      cancel()
      process.waitUntilExit()
      throw error
    }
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

  func observeExit(_ ended: @escaping () -> Void) {
    process.terminationHandler = { _ in ended() }
  }

  var running: Bool { process.isRunning }
  func cancel() { _ = shutdown(handle.fileDescriptor, SHUT_RDWR) }
  @discardableResult
  func join() -> Bool {
    process.waitUntilExit()
    return process.terminationReason == .exit && process.terminationStatus == 0
  }

  func request(_ fields: [String: Any], sequence: Int, state: String,
               identity: [String: String]) throws -> [String: Int] {
    try accountRequest(fields, sequence: sequence, state: state, identity: identity).traffic
  }

  static func validSubject(_ id: String) -> Bool {
    id.hasPrefix("user:") && hex(String(id.dropFirst(5)), length: 16) != nil
  }

  static func validLoginName(_ value: String) -> Bool {
    validMailbox(value) || validSubject(value)
  }

  static func validUserPassword(_ value: String) -> Bool {
    value.unicodeScalars.count >= 8 && value.utf8.count <= 64
      && !value.unicodeScalars.contains { scalar in
        switch scalar.value {
        case 0x00ad, 0x034f, 0x061c, 0x115f...0x1160, 0x17b4...0x17b5,
             0x180b...0x180f, 0x200b...0x200f, 0x2028...0x202e, 0x2060...0x206f,
             0x2800, 0x3164, 0xe000...0xf8ff, 0xfe00...0xfe0f, 0xfeff,
             0xffa0, 0xfff0...0xffff, 0x13430...0x13455, 0x1bca0...0x1bca3,
             0x1d173...0x1d17a, 0xe0000...0xe0fff, 0xf0000...0x10ffff:
          return true
        default:
          return scalar.properties.isWhitespace || scalar.properties.generalCategory == .control
            || scalar.value & 0xfffe == 0xfffe
        }
      }
  }

  static func validMailbox(_ value: String) -> Bool {
    let parts = value.split(separator: "@", omittingEmptySubsequences: false)
    guard parts.count == 2, value.utf8.count <= 254 else { return false }
    let local = parts[0]
    func alphanumeric(_ byte: UInt8) -> Bool {
      (48...57).contains(byte) || (65...90).contains(byte) || (97...122).contains(byte)
    }
    guard (1...64).contains(local.utf8.count), !local.hasPrefix("."), !local.hasSuffix("."),
          !local.contains(".."), local.utf8.allSatisfy({
            alphanumeric($0) || ".!#$%&'*+-/=?^_`{|}~".utf8.contains($0)
          }) else { return false }
    return parts[1].split(separator: ".", omittingEmptySubsequences: false).allSatisfy { label in
      (1...63).contains(label.utf8.count) && !label.hasPrefix("-") && !label.hasSuffix("-")
        && label.utf8.allSatisfy { alphanumeric($0) || $0 == 45 }
    }
  }

  struct Reply {
    let id: String
    let traffic: [String: Int]
    var pixels: Data?
    var nickname: String?
    var mailbox: String?
    var moderation: [String:Any]?
    var published: Bool?
    var accepted: Bool?
    var announcement: [String: Any]?
    var workspace: [String: Any]?
  }

  func accountRequest(_ fields: [String: Any], sequence: Int, state: String,
                      identity: [String: String], pixels: Data? = nil) throws -> Reply {
    if sequence > 0 {
      deadline = DispatchTime.now().uptimeNanoseconds + Self.requestTimeout
    }
    var plain = try JSONSerialization.data(withJSONObject: fields, options: [.withoutEscapingSlashes])
    defer { plain.resetBytes(in: 0..<plain.count) }
    try send(plain)
    plain.resetBytes(in: 0..<plain.count)
    if let pixels {
      guard Self.acceptsAvatar(pixels.count) else { throw AccountSessionError.invalid }
      try send(pixels)
    }

    let value = try reply(maxPlainBytes: state == "workspace" ? 16384 + 1024 : 4096)
    var keys = Set(["sequence", "state", "id", "role", "authority", "deployment", "authentication", "traffic"])
    let actual = value["state"] as? String
    let matchesState = actual == state || (state == "password-replaced" && actual == "password-rejected")
    if state == "profile" { keys.formUnion(["present", "nickname", "mailbox", "moderation"]) }
    if state == "avatar-submitted" { keys.insert("published") }
    if state == "nickname" || state == "avatar-withdrawal" { keys.insert("accepted") }
    if state == "announcement" { keys.insert("announcement") }
    if state == "workspace" { keys.insert("workspace") }
    guard Set(value.keys) == keys,
          value["sequence"] as? Int == sequence, matchesState,
          value["role"] as? String == "user", value["authentication"] as? String == "password",
          let id = value["id"] as? String, Self.validSubject(id),
          identity["id"] != nil || (sequence == 0 && state == "logged-in"),
          identity.allSatisfy({ value[$0.key] as? String == $0.value }),
          let traffic = value["traffic"] as? [String: Int],
          Set(traffic.keys) == ["uploaded", "downloaded", "elapsedMicros"] else {
      throw AccountSessionError.invalid
    }
    if state == "password-replaced" {
      return Reply(id: id, traffic: traffic, accepted: actual == state)
    }
    if state == "profile" {
      guard let present = value["present"] as? Bool,
            let nickname = value["nickname"] as? String, nickname.utf8.count <= 128,
            let moderation = value["moderation"] as? [String:Any],
            let mailbox = value["mailbox"] as? String, Self.validMailbox(mailbox)
      else { throw AccountSessionError.invalid }
      guard present else { return Reply(id: id, traffic: traffic, nickname: nickname, mailbox: mailbox, moderation: moderation) }
      let range = Self.avatarSizes
      let pixels = try readEnvelope(tag: 2, sizes: (range.lowerBound + 48)...(range.upperBound + 48))
      guard Self.acceptsAvatar(pixels.count) else { throw AccountSessionError.invalid }
      return Reply(id: id, traffic: traffic, pixels: pixels, nickname: nickname, mailbox: mailbox, moderation: moderation)
    }
    if state == "avatar-submitted" {
      guard value["published"] is NSNull || value["published"] is Bool else { throw AccountSessionError.invalid }
      return Reply(id: id, traffic: traffic, published: value["published"] as? Bool)
    }
    if state == "nickname" || state == "avatar-withdrawal" {
      guard let accepted = value["accepted"] as? Bool else { throw AccountSessionError.invalid }
      return Reply(id: id, traffic: traffic, accepted: accepted)
    }
    if state == "announcement", !(value["announcement"] is NSNull) {
      guard let notice = value["announcement"] as? [String: Any] else {
        throw AccountSessionError.invalid
      }
      return Reply(id: id, traffic: traffic, announcement: notice)
    }
    if state == "workspace" {
      guard let workspace = value["workspace"] as? [String: Any], workspace["sequence"] as? Int == sequence
      else { throw AccountSessionError.invalid }
      return Reply(id: id, traffic: traffic, workspace: workspace)
    }
    return Reply(id: id, traffic: traffic)
  }

  func replacePassword(_ password: String, newPassword: String? = nil,
                       sequence: Int, identity: [String: String])
      throws -> (password: String?, user: String) {
    var fields: [String: Any] = ["operation": "replacepassword", "sequence": sequence, "password": password]
    if let newPassword { fields["newPassword"] = newPassword }
    let terminal = try accountRequest(fields,
                                      sequence: sequence, state: "password-replaced", identity: identity)
    if terminal.accepted == false { return (nil, terminal.id) }
    let value = try reply()
    guard value.count == 7, value["state"] as? String == "committed",
          value["id"] as? String == terminal.id, value["role"] as? String == "user",
          value["revokesAllDevices"] as? Bool == true,
          let revision = value["revision"] as? Int, revision > 0,
          let hash = value["recordHash"] as? String, Self.hex(hash, length: 32) != nil,
          let replacement = value["password"] as? String, Self.hex(replacement, length: 32) != nil
    else { throw AccountSessionError.invalid }
    return (replacement, terminal.id)
  }

  func management(_ request: [String: Any], authority: String, deployment: String,
                  submitting: (() -> Void)? = nil) throws -> [String: Any] {
    try sendJSON(request)
    let first = try replyFrame()
    if first.tag == 2 { return first.value }
    let challenge = first.value
    guard let submitting,
          challenge.count == 5, challenge["state"] as? String == "confirmation-required",
          challenge["instance"] as? String == authority,
          challenge["deployment"] as? String == deployment,
          let action = challenge["action"] as? NSObject,
          let expected = request["action"] as? NSObject, action == expected,
          let hash = challenge["confirmation"] as? String, Self.hex(hash, length: 32) != nil else {
      throw AccountSessionError.invalid
    }
    // The user already chose this exact action before the request started.
    submitting()
    try sendJSON(["confirmation": hash])
    return try reply()
  }

  func register(_ fields: [String: Any], code: (RegistrationCodePrompt, DispatchTime) -> String?,
                newPassword: () -> String? = { nil },
                confirm: () -> Bool, submitted: () -> Void) throws -> [String: Any]? {
    try sendJSON(fields)
    let initial = try replyFrame()
    if initial.tag == 2 { return initial.value }
    guard initial.value.count == 3, initial.value["state"] as? String == "verification-required",
          let remaining = initial.value["remainingMs"] as? Int,
          (1...300_000).contains(remaining),
          let submission = initial.value["submission"] as? String,
          ["accepted", "unknown"].contains(submission) else { throw AccountSessionError.invalid }
    let expires = DispatchTime.now().uptimeNanoseconds + UInt64(remaining) * 1_000_000
    deadline = expires
    var prompt: RegistrationCodePrompt = submission == "unknown" ? .deliveryUnknown : .sent
    var prepared: [String: Any]
    while true {
      guard let value = code(prompt, DispatchTime(uptimeNanoseconds: expires)) else {
        if DispatchTime.now().uptimeNanoseconds < expires { try sendJSON([:]) }
        return nil
      }
      var answer = ["code": value]
      if let password = newPassword() { answer["newPassword"] = password }
      try sendJSON(answer)
      let reply = try replyFrame()
      if reply.tag == 2 {
        guard reply.value.count == 1, let state = reply.value["state"] as? String,
              ["verification-ended", "mailbox-in-use"].contains(state),
              state != "mailbox-in-use" || fields["recover"] as? Bool == false
        else { throw AccountSessionError.invalid }
        return reply.value
      }
      if reply.value.count == 1, reply.value["state"] as? String == "verification-retry" {
        prompt = .retry
        continue
      }
      prepared = reply.value
      break
    }
    guard prepared.count == 3, prepared["state"] as? String == "prepared",
          let hash = prepared["recordHash"] as? String, Self.hex(hash, length: 32) != nil,
          let revision = prepared["revision"] as? Int, revision > 0 else {
      throw AccountSessionError.invalid
    }
    deadline = min(expires, DispatchTime.now().uptimeNanoseconds + Self.requestTimeout)
    guard confirm() else {
      try sendJSON([:])
      return nil
    }
    submitted()
    try sendJSON(["record_hash": hash])
    let receipt = try reply()
    guard receipt["recordHash"] as? String == hash, receipt["revision"] as? Int == revision
    else { throw AccountSessionError.invalid }
    return receipt
  }

  private func sendJSON(_ value: [String: Any]) throws {
    var plain = try JSONSerialization.data(withJSONObject: value, options: [.withoutEscapingSlashes])
    defer { plain.resetBytes(in: 0..<plain.count) }
    try send(plain)
  }

  private func send(_ plain: Data) throws {
    guard !plain.isEmpty, plain.count <= 131072 else { throw AccountSessionError.invalid }
    let salt = try Self.randomBytes()
    let box = try ChaChaPoly.seal(plain, using: derived(salt, tag: 0), nonce: nonce,
                                  authenticating: context(0) + salt)
    let body = salt + box.ciphertext + box.tag
    var length = UInt32(body.count).bigEndian
    try withUnsafeBytes(of: &length) { try write(Data($0)) }
    try write(body)
  }

  private func reply(tag: UInt8 = 2, maxPlainBytes: Int = 4096) throws -> [String: Any] {
    let frame = try replyFrame(expected: tag, maxPlainBytes: maxPlainBytes)
    return frame.value
  }

  private func replyFrame(expected: UInt8? = nil, maxPlainBytes: Int = 4096) throws -> (tag: UInt8, value: [String: Any]) {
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

  private func readEnvelope(tag: UInt8, sizes: ClosedRange<Int>) throws -> Data {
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
