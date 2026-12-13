import CryptoKit
import Foundation
import LocalAuthentication
import Security

/// Holds the registration proof key on the adapter's serial account queue.
final class AccountRegistration {
  static let approvalPollInterval: TimeInterval = 8
  static let maximumApprovalPollInterval: TimeInterval = 60

  enum Action: Equatable {
    case register, apply, approvalStatus, recover
  }

  static func verificationCode(_ input: String, recovery: Bool) -> String? {
    let raw = input.trimmingCharacters(in: .whitespacesAndNewlines)
    if recovery {
      let code = raw.uppercased()
      return raw.utf8.allSatisfy { $0 < 128 } && code.utf8.count == 16
        && code.utf8.allSatisfy("ABCDEFGHJKLMNPQRSTUVWXYZ23456789".utf8.contains) ? code : nil
    }
    return raw.utf8.count == 8 && raw.utf8.allSatisfy { (48...57).contains($0) } ? raw : nil
  }

  private var root: SymmetricKey?

  func exchange(_ channel: AccountExchange, profile: String, digest: String, deployment: String,
                mailbox: String, action: Action,
                code: (AccountExchange.RegistrationCodePrompt, DispatchTime) -> CodeAnswer.Value?,
                submitted: () -> Void) throws -> AccountExchange.RegistrationReply? {
    let fields: [String: Any] = [
      "profile": profile, "connectionSha256": digest, "mailbox": mailbox,
      "proof": try proof(deployment: deployment, mailbox: mailbox),
      "query": action == .approvalStatus, "apply": action == .apply,
    ]
    return try channel.register(fields, recovery: action == .recover, code: code, submitted: submitted)
  }

  private func proof(deployment: String, mailbox: String) throws -> String {
    let key = try root ?? Self.loadRoot()
    root = key
    let input = Data("Ekdys registration applicant\u{0}\(deployment)\u{0}\(mailbox)".utf8)
    return HMAC<SHA256>.authenticationCode(for: input, using: key)
      .map { String(format: "%02x", $0) }.joined()
  }

  private static func loadRoot() throws -> SymmetricKey {
    let context = LAContext()
    context.interactionNotAllowed = true
    var query: [String: Any] = [
      kSecClass as String: kSecClassGenericPassword,
      kSecAttrService as String: "app.ekdys.registration",
      kSecAttrAccount as String: "applicant",
      kSecAttrSynchronizable as String: false,
      kSecUseAuthenticationContext as String: context,
    ]
    #if os(macOS)
    query[kSecUseDataProtectionKeychain as String] = true
    #endif

    let readQuery = query.merging([kSecReturnData as String: true]) { first, _ in first }
    var value: CFTypeRef?
    let found = SecItemCopyMatching(readQuery as CFDictionary, &value)
    if found == errSecSuccess { return try readRoot(value) }
    #if os(macOS)
    // Ad hoc desktop builds can complete a single registration in one launch.
    if found == errSecMissingEntitlement && !SavedAccount.hasSignedApplicationIdentity {
      return SymmetricKey(size: .bits256)
    }
    #endif
    guard found == errSecItemNotFound else { throw AccountSessionError.transport }

    let root = SymmetricKey(size: .bits256)
    var bytes = root.withUnsafeBytes { Data($0) }
    defer { bytes.resetBytes(in: 0..<bytes.count) }
    query[kSecAttrAccessible as String] = kSecAttrAccessibleAfterFirstUnlockThisDeviceOnly
    query[kSecValueData as String] = bytes
    switch SecItemAdd(query as CFDictionary, nil) {
    case errSecSuccess:
      return root
    case errSecDuplicateItem:
      var current: CFTypeRef?
      guard SecItemCopyMatching(readQuery as CFDictionary, &current) == errSecSuccess
      else { throw AccountSessionError.transport }
      return try readRoot(current)
    case errSecMissingEntitlement:
      #if os(macOS)
      if !SavedAccount.hasSignedApplicationIdentity { return root }
      #endif
      throw AccountSessionError.transport
    default:
      throw AccountSessionError.transport
    }
  }

  private static func readRoot(_ value: CFTypeRef?) throws -> SymmetricKey {
    guard var bytes = value as? Data else { throw AccountSessionError.invalid }
    defer { bytes.resetBytes(in: 0..<bytes.count) }
    guard bytes.count == 32 else { throw AccountSessionError.invalid }
    return SymmetricKey(data: bytes)
  }

  /// Joins one UI submission or cancellation with the ongoing native exchange.
  final class CodeAnswer {
    typealias Value = (code: String, password: String?)
    private let ready = DispatchSemaphore(value: 0)
    private let lock = NSLock()
    private var resolved = false
    private var value: Value?

    func complete(_ answer: Value?) {
      lock.lock()
      defer { lock.unlock() }
      guard !resolved else { return }
      resolved = true
      value = answer
      ready.signal()
    }

    func wait(until deadline: DispatchTime) -> Value? {
      let received = ready.wait(timeout: deadline) == .success
      lock.lock()
      defer { lock.unlock() }
      resolved = true
      let answer = received ? value : nil
      value = nil
      return answer
    }
  }

  static func validLabels(_ labels: [String: String]) -> Bool {
    let keys = ["mailbox", "registrationCode", "recoveryCode", "send", "sendApplication", "approvalRetry",
      "codeExpires", "deliveryUnknown", "recoveryDelivery", "verificationRetry", "registrationEnded", "recoveryEnded",
      "registrationFailed", "recoveryFailed", "registrationUnknown", "recoveryUnknown", "registrationSent", "created",
      "recovered", "pending-approval", "waitingApproval", "approved", "rejected", "not-submitted", "email-unavailable",
      "mail-not-configured", "email-route-unavailable", "mailbox-in-use", "invalid", "confirm", "newPassword",
      "repeatPassword", "invalidPassword", "passwordMismatch"]
    return labels.count == keys.count && keys.allSatisfy { key in
      labels[key].map { !$0.isEmpty && $0.utf8.count <= 4096 && !$0.utf8.contains(0) } == true
    }
  }
}
