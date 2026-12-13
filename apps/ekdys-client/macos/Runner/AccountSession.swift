import CryptoKit
import Foundation

// One authenticated local connection to the bundled CLI's existing login command.
// File handles and the child remain owned by this session until it is reaped.
final class AccountSession {
  private static let avatarFrameBytes = 2 + 64 * 64 * 4
  static let avatarSizes = avatarFrameBytes...(avatarFrameBytes * 7)

  static func acceptsAvatar(_ size: Int) -> Bool {
    avatarSizes.contains(size) && size.isMultiple(of: avatarFrameBytes)
  }

  private let process: Process
  private let channel: AccountChannel

  static func protectInput() -> Bool {
    AccountChannel.protectInput()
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
    let (parent, peer) = try AccountChannel.socketPair()
    let child = FileHandle(fileDescriptor: peer, closeOnDealloc: true)
    defer { try? child.close() }
    channel = AccountChannel(handle: parent, profile: binding, root: root)
    process = Process()
    process.executableURL = cli
    process.arguments = ["server", operation.rawValue, publicBinding] + (approvalChannel == nil ? [] : ["--protected-approvals"])
    process.environment = ["LANG": "en_US.UTF-8"]
    process.standardInput = child
    process.standardOutput = FileHandle.nullDevice
    process.standardError = approvalChannel ?? FileHandle.nullDevice
    try process.run()
    do {
      try channel.initialize(root)
    } catch {
      cancel()
      process.waitUntilExit()
      throw error
    }
  }

  static func hex(_ string: String, length: Int? = nil, max: Int = 32768) -> Data? {
    AccountChannel.hex(string, length: length, max: max)
  }

  func observeExit(_ ended: @escaping () -> Void) {
    process.terminationHandler = { _ in ended() }
  }

  var running: Bool { process.isRunning }
  func cancel() { channel.cancel() }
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
      channel.deadline = DispatchTime.now().uptimeNanoseconds + AccountChannel.requestTimeout
    }
    var plain = try JSONSerialization.data(withJSONObject: fields, options: [.withoutEscapingSlashes])
    defer { plain.resetBytes(in: 0..<plain.count) }
    try channel.send(plain)
    plain.resetBytes(in: 0..<plain.count)
    if let pixels {
      guard Self.acceptsAvatar(pixels.count) else { throw AccountSessionError.invalid }
      try channel.send(pixels)
    }

    let value = try channel.reply(maxPlainBytes: state == "workspace" ? 16384 + 1024 : 4096)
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
      let pixels = try channel.readEnvelope(tag: 2, sizes: (range.lowerBound + 48)...(range.upperBound + 48))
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
    let value = try channel.reply()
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
    try channel.sendJSON(request)
    let first = try channel.replyFrame()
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
    try channel.sendJSON(["confirmation": hash])
    return try channel.reply()
  }

  func register(_ fields: [String: Any], code: (RegistrationCodePrompt, DispatchTime) -> String?,
                newPassword: () -> String? = { nil },
                confirm: () -> Bool, submitted: () -> Void) throws -> [String: Any]? {
    try channel.sendJSON(fields)
    let initial = try channel.replyFrame()
    if initial.tag == 2 { return initial.value }
    guard initial.value.count == 3, initial.value["state"] as? String == "verification-required",
          let remaining = initial.value["remainingMs"] as? Int,
          (1...300_000).contains(remaining),
          let submission = initial.value["submission"] as? String,
          ["accepted", "unknown"].contains(submission) else { throw AccountSessionError.invalid }
    let expires = DispatchTime.now().uptimeNanoseconds + UInt64(remaining) * 1_000_000
    channel.deadline = expires
    var prompt: RegistrationCodePrompt = submission == "unknown" ? .deliveryUnknown : .sent
    var prepared: [String: Any]
    while true {
      guard let value = code(prompt, DispatchTime(uptimeNanoseconds: expires)) else {
        if DispatchTime.now().uptimeNanoseconds < expires { try channel.sendJSON([:]) }
        return nil
      }
      var answer = ["code": value]
      if let password = newPassword() { answer["newPassword"] = password }
      try channel.sendJSON(answer)
      let reply = try channel.replyFrame()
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
    channel.deadline = min(expires, DispatchTime.now().uptimeNanoseconds + AccountChannel.requestTimeout)
    guard confirm() else {
      try channel.sendJSON([:])
      return nil
    }
    submitted()
    try channel.sendJSON(["record_hash": hash])
    let receipt = try channel.reply()
    guard receipt["recordHash"] as? String == hash, receipt["revision"] as? Int == revision
    else { throw AccountSessionError.invalid }
    return receipt
  }
}
