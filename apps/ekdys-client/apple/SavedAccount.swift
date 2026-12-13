import CryptoKit
import Foundation
import LocalAuthentication
import Security

/// The single saved account is scoped to this install and exact server profile.
struct SavedAccount: Codable, Equatable {
  let user: String
  let digest: String
  let token: String

  private static var query: [String: Any] {
    let context = LAContext()
    context.interactionNotAllowed = true
    var attributes: [String: Any] = [
      kSecClass as String: kSecClassGenericPassword,
      kSecAttrService as String: "app.ekdys.account",
      kSecAttrAccount as String: "remembered-session",
      kSecAttrSynchronizable as String: false,
      kSecUseAuthenticationContext as String: context,
    ]
    #if os(macOS)
    attributes[kSecUseDataProtectionKeychain as String] = true
    #endif
    return attributes
  }

  static func token() -> String {
    SymmetricKey(size: .bits256).withUnsafeBytes {
      $0.map { String(format: "%02x", $0) }.joined()
    }
  }

  #if os(macOS)
  static var hasSignedApplicationIdentity: Bool {
    guard let task = SecTaskCreateFromSelf(nil), let bundleID = Bundle.main.bundleIdentifier,
          let application = SecTaskCopyValueForEntitlement(task, "com.apple.application-identifier" as CFString, nil) as? String,
          let team = SecTaskCopyValueForEntitlement(task, "com.apple.developer.team-identifier" as CFString, nil) as? String
    else { return false }
    return !team.isEmpty && application.hasSuffix(".\(bundleID)")
  }

  static func needsSetup() -> Bool {
    SecItemCopyMatching(query as CFDictionary, nil) == errSecItemNotFound
  }
  #endif

  static func read(_ digest: String) throws -> SavedAccount? {
    var result: CFTypeRef?
    let query = self.query.merging([kSecReturnData as String: true]) { old, _ in old }
    let status = SecItemCopyMatching(query as CFDictionary, &result)
    if status == errSecItemNotFound { return nil }
    guard status == errSecSuccess, var bytes = result as? Data else {
      throw NSError(domain: NSOSStatusErrorDomain, code: Int(status == errSecSuccess ? errSecDecode : status))
    }
    defer { bytes.resetBytes(in: 0..<bytes.count) }
    guard bytes.count <= 256, let saved = try? JSONDecoder().decode(Self.self, from: bytes),
          AccountChannel.hex(saved.digest, length: 32) != nil, AccountExchange.validSubject(saved.user),
          AccountChannel.hex(saved.token, length: 32) != nil else {
      throw NSError(domain: NSOSStatusErrorDomain, code: Int(errSecDecode))
    }
    return saved.digest == digest ? saved : nil
  }

  func save() -> OSStatus {
    guard var bytes = try? JSONEncoder().encode(self) else { return errSecParam }
    defer { bytes.resetBytes(in: 0..<bytes.count) }
    let query = Self.query
    let values: [String: Any] = [
      kSecValueData as String: bytes,
      kSecAttrAccessible as String: kSecAttrAccessibleWhenUnlockedThisDeviceOnly,
    ]
    let updated = SecItemUpdate(query as CFDictionary, values as CFDictionary)
    guard updated == errSecItemNotFound else { return updated }
    let attributes = query.merging(values) { first, _ in first }
    let added = SecItemAdd(attributes as CFDictionary, nil)
    if added == errSecDuplicateItem {
      return SecItemUpdate(query as CFDictionary, values as CFDictionary)
    }
    return added
  }

  static func remove() -> Bool {
    let status = SecItemDelete(query as CFDictionary)
    return status == errSecSuccess || status == errSecItemNotFound
  }
}
